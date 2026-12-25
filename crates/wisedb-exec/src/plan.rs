//! Planner (Day 52): rows kahan se aayengi, aur ORDER BY index se milega ya sort karna padega.
//!
//! Primary key puri mili -> `get_row`. Table ke stats hon (Day 56, `ANALYZE` / auto) to har rasta, poori table aur
//! inverted index samet, `cost.rs` se tola jaata hai aur sabse sasta chalta hai. Stats na hon to neeche wale niyam: Warna har **ordered path** (pk, har
//! secondary index) ko dekho: kitne leading columns `==` mein hain, agle column par range hai?, aur kya uska order
//! ORDER BY se mel khata hai? Sabse achha path jeetta hai; koi kaam ka na ho to poori table. Planner sirf "kitni rows
//! padhni" tay karta hai: poora filter hamesha rows par dobara lagta hai.

use std::collections::{BTreeMap, HashSet};

use wisedb_lang::{CmpOp, Expr, OrderKey};
use wisedb_model::{
    encode_datum, Bound, ColType, ColumnDef, DataModel, Datum, JsonPath, KeyRange, PathSeg, Probe,
    TableSchema, TableStats,
};
use wisedb_storage::WorkMem;

use crate::cost;
use crate::error::{ExecError, Result};
use crate::eval::{columns as expr_columns, eq_conjuncts, paths as expr_paths};
use crate::executor::{check_path, coerce, out_columns, row_get, Executor, Rows};

/// Select ka source: kuch padhe bina tay hota hai ki rows kahan se aayengi.
#[derive(Clone, Debug)]
pub(crate) enum Plan {
    /// Primary key equality: ek `get_row`.
    Pk(Vec<Datum>),
    /// Primary key ke prefix / range par scan.
    PkRange(KeyRange),
    /// Secondary index par prefix / range scan.
    Index { index: String, range: KeyRange },
    /// JSON inverted index se candidates (pk order), Day 55.
    Inverted(Probe),
    /// Poori table (pk order).
    Full,
    /// Wide-column: ek partition.
    Partition(Vec<Datum>),
    /// Document: ek id.
    DocId(Datum),
    /// Document collection ka poora scan.
    DocFull,
    /// Source ka order ORDER BY se mel nahi khaata: saari rows lekar sort.
    Sorted {
        source: Box<Plan>,
        keys: Vec<OrderKey>,
    },
}

// Filter ke top-level `and` wale `col <op> value`.
pub(crate) fn conjuncts<'a>(expr: &'a Expr, out: &mut Vec<(&'a str, CmpOp, &'a Datum)>) {
    match expr {
        Expr::Cmp { col, op, value } => out.push((col, *op, value)),
        Expr::And(a, b) => {
            conjuncts(a, out);
            conjuncts(b, out);
        }
        // or / not ke andar ki shartein har row par lagu nahi hoti: unse seema nahi banate
        _ => {}
    }
}

// `path` kis inverted-index column mein aur uske andar kahan? (`None` = index se nahi dekh sakte.)
fn inverted_target<'a>(
    schema: &TableSchema,
    path: &'a JsonPath,
) -> Option<(Option<usize>, &'a [PathSeg])> {
    if schema.model == DataModel::Document {
        return match path.root() {
            "id" => None,
            "doc" => Some((None, path.rest())),
            _ => Some((None, &path.segs)),
        };
    }
    let col = schema.columns.iter().position(|c| c.name == path.root())?;
    Some((Some(col), path.rest()))
}

// Ek shart ka term: pehle path wala index (chhota), warna "saare paths" wala.
fn inverted_term(
    schema: &TableSchema,
    col: Option<usize>,
    inner: &[PathSeg],
    element: bool,
    value: &Datum,
) -> Option<Probe> {
    let usable = |specific: bool| {
        schema
            .inverted
            .iter()
            .filter(move |ix| ix.col == col && ix.path.is_some() == specific)
    };
    usable(true)
        .chain(usable(false))
        .find_map(|ix| ix.term(inner, element, value))
        .map(Probe::Term)
}

// Filter se index probe. Nateeja hamesha filter ka superset: `and` mein koi ek hissa bhi kaafi, `or` mein dono chahiye,
// `not` / range / exists se kuch nahi.
pub(crate) fn inverted_probe(schema: &TableSchema, expr: &Expr) -> Option<Probe> {
    match expr {
        // document ka seedha field. Relational column par `==` index se nahi: JSON column par wo type error deta hai.
        Expr::Cmp {
            col,
            op: CmpOp::Eq,
            value,
        } if schema.model == DataModel::Document && col != "id" && col != "doc" => {
            inverted_term(schema, None, &[PathSeg::Key(col.clone())], false, value)
        }
        Expr::PathCmp {
            path,
            op: CmpOp::Eq,
            value,
        } => {
            let (col, inner) = inverted_target(schema, path)?;
            inverted_term(schema, col, inner, false, value)
        }
        Expr::Contains { path, value } => {
            let (col, inner) = inverted_target(schema, path)?;
            inverted_term(schema, col, inner, true, value)
        }
        Expr::And(a, b) => match (inverted_probe(schema, a), inverted_probe(schema, b)) {
            (Some(a), Some(b)) => Some(Probe::And(flatten(a, b, true))),
            (one, other) => one.or(other),
        },
        Expr::Or(a, b) => {
            let (a, b) = (inverted_probe(schema, a)?, inverted_probe(schema, b)?);
            Some(Probe::Or(flatten(a, b, false)))
        }
        _ => None,
    }
}

// `a and b and c` = ek hi merge-join, ped nahi.
fn flatten(a: Probe, b: Probe, and: bool) -> Vec<Probe> {
    let mut out = Vec::new();
    for p in [a, b] {
        match p {
            Probe::And(v) if and => out.extend(v),
            Probe::Or(v) if !and => out.extend(v),
            one => out.push(one),
        }
    }
    out
}

// Ek column par filter se nikli jaankari.
#[derive(Default)]
pub(crate) struct ColBounds {
    pub(crate) eq: Option<Datum>,
    pub(crate) lower: Option<Bound>,
    pub(crate) upper: Option<Bound>,
}

// `new` purani seema se tang hai? (lower: badi value, upper: chhoti; barabar par exclusive.)
fn tighten(slot: &mut Option<Bound>, new: Bound, lower: bool) {
    let better = match slot {
        None => true,
        Some(old) => match new.value.cmp(&old.value) {
            std::cmp::Ordering::Greater => lower,
            std::cmp::Ordering::Less => !lower,
            std::cmp::Ordering::Equal => !new.inclusive,
        },
    };
    if better {
        *slot = Some(new);
    }
}

pub(crate) fn column_bounds(col: &ColumnDef, conj: &[(&str, CmpOp, &Datum)]) -> ColBounds {
    let mut out = ColBounds::default();
    for &(name, op, value) in conj {
        if name != col.name {
            continue;
        }
        // type mel na khaye (jaise Int column vs 1.5) to seema mat banao: filter rows par waise bhi lagta hai
        let Ok(v) = coerce(col, value.clone()) else {
            continue;
        };
        // Null ke saath `<`, `>` kabhi sach nahi: seema bekaar
        if v == Datum::Null && op != CmpOp::Eq {
            continue;
        }
        let bound = |value: Datum, inclusive: bool| Bound { value, inclusive };
        // Float zero: tulna mein -0.0 == 0.0, par index mein do alag keys. Isliye dono ko dhakne wali seema.
        let zero = col.ty == ColType::Float && matches!(v, Datum::Float(f) if f == 0.0);
        let (neg, pos) = if zero {
            (Datum::Float(-0.0), Datum::Float(0.0))
        } else {
            (v.clone(), v.clone())
        };
        match op {
            CmpOp::Eq if zero => {
                tighten(&mut out.lower, bound(neg, true), true);
                tighten(&mut out.upper, bound(pos, true), false);
            }
            CmpOp::Eq => {
                out.eq.get_or_insert(v);
            }
            CmpOp::Gt => tighten(&mut out.lower, bound(pos, false), true),
            CmpOp::Ge => tighten(&mut out.lower, bound(neg, true), true),
            CmpOp::Lt => tighten(&mut out.upper, bound(neg, false), false),
            CmpOp::Le => tighten(&mut out.upper, bound(pos, true), false),
        }
    }
    out
}

// Kya source ka order `seq` (column, desc), jo aakhir mein unique ho jaata hai, `order` ko poora karta hai?
// `constant` columns ki value har row mein ek hai, to wo order par asar nahi daalte.
fn satisfies(order: &[OrderKey], seq: &[(&str, bool)], constant: &HashSet<&str>) -> bool {
    let mut seen = HashSet::new();
    let mut seq = seq
        .iter()
        .filter(|(c, _)| !constant.contains(c) && seen.insert(*c));
    let mut next = seq.next();
    for key in order {
        if constant.contains(key.col.as_str()) {
            continue;
        }
        match next {
            // seq ke saare columns lag chuke: rows unique ho chuki, aage ke order columns ka asar nahi
            None => return true,
            Some(&(c, desc)) if c == key.col && desc == key.desc => next = seq.next(),
            Some(_) => return false,
        }
    }
    true
}

// ORDER BY ke columns maujood aur sort hone layak hain?
fn check_order(schema: &TableSchema, order: &[OrderKey]) -> Result<()> {
    // document schemaless hai: koi bhi field naam chalta hai
    if schema.model == DataModel::Document {
        return Ok(());
    }
    for key in order {
        let col = schema
            .columns
            .iter()
            .find(|c| c.name == key.col)
            .ok_or_else(|| ExecError::NoSuchColumn {
                table: schema.name.clone(),
                column: key.col.clone(),
            })?;
        if !col.ty.is_keyable() {
            return Err(ExecError::BadValue(format!(
                "`{}` par order nahi ho sakta",
                col.name
            )));
        }
    }
    Ok(())
}

// Path ka score: (poora unique match, `==` columns, range?, order mel?, pk?). Bada jeetta hai.
type Score = (bool, usize, bool, bool, bool);

// Ek mumkin rasta: (niyam wala score, plan, order mel?).
type Candidate = (Score, Plan, bool);

// Relational access path: pk ya ek index.
struct Path<'a> {
    // `None` = primary key.
    index: Option<&'a str>,
    cols: Vec<(usize, bool)>,
    unique: bool,
}

fn relational(
    schema: &TableSchema,
    conj: &[(&str, CmpOp, &Datum)],
    order: &[OrderKey],
    limit: Option<usize>,
) -> (Vec<Candidate>, bool) {
    let name = |i: usize| schema.columns[i].name.as_str();
    let bounds: Vec<ColBounds> = schema
        .columns
        .iter()
        .map(|c| column_bounds(c, conj))
        .collect();
    let constant: HashSet<&str> = (0..bounds.len())
        .filter(|&i| bounds[i].eq.is_some())
        .map(name)
        .collect();
    // poori primary key mili: ek hi row, order apne aap
    let pk: Option<Vec<Datum>> = schema
        .primary_key
        .iter()
        .map(|&i| bounds[i].eq.clone())
        .collect();
    if let Some(pk) = pk {
        // isse sasta kuch nahi: akela candidate
        return (
            vec![((true, usize::MAX, true, true, true), Plan::Pk(pk), true)],
            true,
        );
    }
    let pk_path = Path {
        index: None,
        cols: schema.primary_key.iter().map(|&i| (i, false)).collect(),
        unique: true,
    };
    let paths = std::iter::once(pk_path).chain(schema.indexes.iter().map(|ix| {
        Path {
            index: Some(ix.name.as_str()),
            cols: ix
                .columns()
                .into_iter()
                .enumerate()
                .map(|(i, c)| (c, ix.order(i) == wisedb_model::SortOrder::Desc))
                .collect(),
            unique: ix.unique,
        }
    }));
    // poori table pk order mein aati hai
    let pk_seq: Vec<(&str, bool)> = schema
        .primary_key
        .iter()
        .map(|&i| (name(i), false))
        .collect();
    let full_sorted = satisfies(order, &pk_seq, &constant);
    let mut found: Vec<Candidate> = Vec::new();
    for path in paths {
        let eq: Vec<Datum> = path
            .cols
            .iter()
            .map_while(|&(c, _)| bounds[c].eq.clone())
            .collect();
        let p = eq.len();
        let mut range = KeyRange::equal(eq);
        if let Some(&(c, _)) = path.cols.get(p) {
            range.lower = bounds[c].lower.clone();
            range.upper = bounds[c].upper.clone();
            // sirf upar ki seema: Null (sabse chhota) rows filter mein vaise bhi girengi, scan hi mat karo
            if range.lower.is_none() && range.upper.is_some() {
                range.lower = Some(Bound {
                    value: Datum::Null,
                    inclusive: false,
                });
            }
        }
        let ranged = range.lower.is_some() || range.upper.is_some();
        // index ke baad bache columns, phir pk (entry key mein pk hi aata hai)
        let seq: Vec<(&str, bool)> = path.cols[p..]
            .iter()
            .map(|&(c, desc)| (name(c), desc))
            .chain(pk_seq.iter().copied())
            .collect();
        let sorted = satisfies(order, &seq, &constant);
        // sirf order ke liye index tabhi: limit ho (warna har row ka random lookup sort se mehenga)
        let order_only = sorted && !order.is_empty() && !full_sorted && limit.is_some();
        if p == 0 && !ranged && !order_only {
            continue;
        }
        let point = path.unique && p == path.cols.len() && !range.eq.contains(&Datum::Null);
        // zyada eq columns > range > order mel > pk (row lookup bachta hai); barabari par pehla
        let score = (point, p, ranged, sorted, path.index.is_none());
        let plan = match path.index {
            None => Plan::PkRange(range),
            Some(index) => Plan::Index {
                index: index.to_string(),
                range,
            },
        };
        found.push((score, plan, sorted));
    }
    (found, full_sorted)
}

// Stats na hon to: sabse bade score wala rasta (barabari par pehla); koi na ho to poori table. Inverted index
// (equality) poori table, sirf-range aur sirf-order wale raste se behtar; pk / index ke `==` columns wala usse aage.
fn by_rules(
    found: Vec<Candidate>,
    full_sorted: bool,
    inverted: Option<(Plan, bool)>,
) -> (Plan, bool) {
    let mut best: Option<Candidate> = None;
    for c in found {
        if best.as_ref().is_none_or(|b| c.0 > b.0) {
            best = Some(c);
        }
    }
    let (plan, sorted) = best.map_or((Plan::Full, full_sorted), |(_, p, s)| (p, s));
    let weak = match &plan {
        Plan::Full => true,
        Plan::PkRange(r) | Plan::Index { range: r, .. } => r.eq.is_empty(),
        _ => false,
    };
    match inverted {
        Some(inverted) if weak => inverted,
        _ => (plan, sorted),
    }
}

// Stats hon to: har rasta (poori table aur inverted index samet) ki cost, sabse sasta.
fn by_cost(
    schema: &TableSchema,
    stats: &TableStats,
    filter: Option<&Expr>,
    order: &[OrderKey],
    limit: Option<usize>,
    options: impl IntoIterator<Item = (Plan, bool)>,
    fallback: (Plan, bool),
) -> (Plan, bool) {
    let out = cost::estimate_rows(schema, stats, filter);
    let price = |plan: &Plan, sorted: bool| {
        cost::cost(schema, stats, plan, (out, sorted, !order.is_empty(), limit))
    };
    let mut best = (price(&fallback.0, fallback.1), fallback);
    for (plan, sorted) in options {
        let c = price(&plan, sorted);
        if c < best.0 {
            best = (c, (plan, sorted));
        }
    }
    best.1
}

impl Plan {
    // `EXPLAIN` mein dikhne wala naam.
    pub(crate) fn describe(&self) -> String {
        match self {
            Plan::Pk(_) => "PkGet".into(),
            // sirf `==` wale leading columns = prefix; neeche / upar seema bhi ho to range
            Plan::PkRange(r) if r.lower.is_none() && r.upper.is_none() => "PkPrefix".into(),
            Plan::PkRange(_) => "PkRange".into(),
            Plan::Index { index, .. } => format!("IndexScan({index})"),
            Plan::Inverted(_) => "InvertedIndex".into(),
            Plan::Full => "SeqScan".into(),
            Plan::Partition(_) => "PartitionScan".into(),
            Plan::DocId(_) => "DocGet".into(),
            Plan::DocFull => "DocScan".into(),
            Plan::Sorted { source, .. } => format!("Sort({})", source.describe()),
        }
    }

    // `describe`, par sort ke upar limit ho to `TopN` (Day 57).
    pub(crate) fn describe_limited(&self, limit: Option<usize>) -> String {
        match (self, limit) {
            (Plan::Sorted { source, .. }, Some(_)) => format!("TopN({})", source.describe()),
            _ => self.describe(),
        }
    }

    // Is plan se zyada se zyada ek hi row aa sakti hai?
    pub(crate) fn is_point(&self) -> bool {
        match self {
            Plan::Pk(_) | Plan::DocId(_) => true,
            Plan::Sorted { source, .. } => source.is_point(),
            _ => false,
        }
    }
}

impl Executor {
    // Kaunsa source, aur zaroorat ho to upar sort. Kuch padhta nahi.
    pub(crate) fn plan_select(
        &self,
        schema: &TableSchema,
        filter: Option<&Expr>,
        order: &[OrderKey],
        limit: Option<usize>,
    ) -> Result<Plan> {
        let names = out_columns(schema);
        if schema.model != DataModel::Document {
            let mut used = Vec::new();
            if let Some(f) = filter {
                expr_columns(f, &mut used);
            }
            for c in used {
                if !names.contains(&c) {
                    return Err(ExecError::NoSuchColumn {
                        table: schema.name.clone(),
                        column: c,
                    });
                }
            }
        }
        // nested path sirf JSON column par (document mein har field chalta hai)
        if let Some(f) = filter {
            let mut used = Vec::new();
            expr_paths(f, &mut used);
            for path in used {
                check_path(schema, path)?;
            }
        }
        check_order(schema, order)?;
        let mut conj = Vec::new();
        let mut eqs = Vec::new();
        if let Some(f) = filter {
            conjuncts(f, &mut conj);
            eq_conjuncts(f, &mut eqs);
        }
        let eq_of = |col: &str| eqs.iter().find(|(c, _)| c == col).map(|(_, v)| v.clone());
        let probe = match filter {
            Some(f) if !schema.inverted.is_empty() => inverted_probe(schema, f),
            _ => None,
        };
        // stats sirf tab padho jab chunne ko kuch ho (document / relational, ek se zyada rasta)
        let stats = || self.db().table_stats(schema).filter(|s| s.rows > 0);
        let (plan, sorted) = match schema.model {
            DataModel::Relational => {
                let (found, full_sorted) = relational(schema, &conj, order, limit);
                // inverted index pks primary-key order mein deta hai
                let inverted = probe.map(|probe| {
                    let constant: HashSet<&str> = eqs.iter().map(|(c, _)| c.as_str()).collect();
                    let pk_seq: Vec<(&str, bool)> = schema
                        .primary_key
                        .iter()
                        .map(|&i| (schema.columns[i].name.as_str(), false))
                        .collect();
                    let sorted = satisfies(order, &pk_seq, &constant);
                    (Plan::Inverted(probe), sorted)
                });
                let choice = !matches!(found.first(), Some((_, Plan::Pk(_), _)))
                    && (!found.is_empty() || inverted.is_some());
                match choice.then(stats).flatten() {
                    Some(stats) => {
                        let options = found.into_iter().map(|(_, p, s)| (p, s)).chain(inverted);
                        let full = (Plan::Full, full_sorted);
                        by_cost(schema, &stats, filter, order, limit, options, full)
                    }
                    None => by_rules(found, full_sorted, inverted),
                }
            }
            DataModel::WideColumn => {
                let part: Option<Vec<Datum>> = schema
                    .partition_key
                    .iter()
                    .map(|&i| {
                        eq_of(&schema.columns[i].name)
                            .map(|v| coerce(&schema.columns[i], v))
                            .transpose()
                    })
                    .collect::<Result<Option<Vec<_>>>>()?;
                let Some(part) = part else {
                    return Err(ExecError::Unsupported(
                        "wide-column read mein saare partition columns par == chahiye (full scan nahi)"
                            .into(),
                    ));
                };
                // partition ke andar rows clustering order mein hi padi hain
                let constant: HashSet<&str> = eqs.iter().map(|(c, _)| c.as_str()).collect();
                let seq: Vec<(&str, bool)> = schema
                    .clustering_key
                    .iter()
                    .enumerate()
                    .map(|(n, &i)| {
                        let desc = schema.clustering_desc.get(n).copied().unwrap_or(false);
                        (schema.columns[i].name.as_str(), desc)
                    })
                    .collect();
                let sorted = satisfies(order, &seq, &constant);
                (Plan::Partition(part), sorted)
            }
            DataModel::Document => match eq_of("id") {
                Some(id) => (Plan::DocId(id), true),
                None => {
                    let sorted = satisfies(order, &[("id", false)], &HashSet::new());
                    match probe {
                        // bahut aam value par poora scan sasta ho sakta hai
                        Some(probe) => match stats() {
                            Some(stats) => by_cost(
                                schema,
                                &stats,
                                filter,
                                order,
                                limit,
                                [(Plan::Inverted(probe), sorted)],
                                (Plan::DocFull, sorted),
                            ),
                            None => (Plan::Inverted(probe), sorted),
                        },
                        None => (Plan::DocFull, sorted),
                    }
                }
            },
        };
        Ok(if sorted {
            plan
        } else {
            Plan::Sorted {
                source: Box::new(plan),
                keys: order.to_vec(),
            }
        })
    }
}

// Row ki sort key: bytes ka order = ORDER BY ka order (index wali encoding hi), ant mein pk taaki key unique ho.
fn sort_key(schema: &TableSchema, row: &[Datum], keys: &[OrderKey]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let push = |out: &mut Vec<u8>, d: &Datum, desc: bool| {
        let start = out.len();
        encode_datum(out, d);
        if desc {
            // encoding prefix-free hai, to bytes ulte karne se order ulta ho jaata hai
            out[start..].iter_mut().for_each(|b| *b = !*b);
        }
    };
    for k in keys {
        let mut value = row_get(schema, row, &k.col)?.unwrap_or(Datum::Null);
        // document field mein Int aur Float mile-jule ho sakte hain: dono ko ek number line par
        if schema.model == DataModel::Document && k.col != "id" {
            if let Datum::Int(i) = value {
                value = Datum::Float(i as f64);
            }
        }
        push(&mut out, &value, k.desc);
    }
    match schema.model {
        DataModel::Relational => {
            for &i in &schema.primary_key {
                push(&mut out, &row[i], false);
            }
        }
        DataModel::WideColumn => {
            for (n, &i) in schema.clustering_key.iter().enumerate() {
                let desc = schema.clustering_desc.get(n).copied().unwrap_or(false);
                push(&mut out, &row[i], desc);
            }
        }
        DataModel::Document => push(&mut out, &row[0], false),
    }
    Ok(out)
}

/// Sort wala source: `after` (sort key) ke baad ki sabse chhoti `page` rows. `page` diya ho to memory O(page):
/// bada wala turant bahar. Rows buffer mein `work` mein gini jaati hain. Resume key = sort key.
pub(crate) fn sorted<'a>(
    source: Rows<'a>,
    schema: &TableSchema,
    keys: &[OrderKey],
    after: Option<&[u8]>,
    page: Option<usize>,
    work: &mut WorkMem,
) -> Result<Rows<'a>> {
    let mut kept: BTreeMap<Vec<u8>, (usize, Vec<Datum>)> = BTreeMap::new();
    // abhi buffer mein kitna, aur ab tak `work` mein kitna charge hua
    let (mut held, mut charged) = (0usize, 0usize);
    if page == Some(0) {
        return Ok(Box::new(std::iter::empty()));
    }
    for item in source {
        let (_, row) = item?;
        let key = sort_key(schema, &row, keys)?;
        if after.is_some_and(|a| key.as_slice() <= a) {
            continue;
        }
        let bytes = key.len() + Datum::row_mem_bytes(&row);
        held += bytes;
        kept.insert(key, (bytes, row));
        if page.is_some_and(|p| kept.len() > p) {
            if let Some((_, (b, _))) = kept.pop_last() {
                held -= b;
            }
        }
        if held > charged {
            work.charge(held - charged)?;
            charged = held;
        }
    }
    Ok(Box::new(kept.into_iter().map(|(k, (_, row))| Ok((k, row)))))
}
