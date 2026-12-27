//! Aggregation pipeline (Day 57): `scan -> filter -> aggregate -> having -> sort / top-n -> offset -> limit`.
//!
//! - **Aggregate:** group key index order se aa rahi ho to *stream* (ek waqt mein ek group), warna *hash* (saare groups
//!   `work_mem` ke andar; ordered map, taaki bina `order by` ke bhi nateeja har baar wahi ho).
//! - **Partial / Final:** har group ka [`State`] `update` hota hai, do states `merge` ho sakte hain, `finish` se value.
//!   Sharding mein har range partial banayegi aur coordinator merge karega; ek node par bhi `Final(Partial(x))`.
//! - **Top-N:** `order by` + `limit` par buffer mein sirf `offset + limit` rows.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::BTreeMap;

use wisedb_lang::{AggExpr, AggFn, AggItem, AggQuery, Expr, OrderKey};
use wisedb_model::{ColType, DataModel, Datum, JsonPath, ModelTxn, TableSchema};
use wisedb_storage::WorkMem;

use crate::error::{ExecError, Result};
use crate::eval::{columns, eval, json_to_datum, RowView};
use crate::executor::{check_path, out_columns, row_get, row_path, Executor, Need};
use crate::plan::Plan;

/// Aggregate query ka nateeja, `EXPLAIN` ki jaankari ke saath.
pub(crate) struct Output {
    pub(crate) cols: Vec<String>,
    pub(crate) rows: Vec<Vec<Datum>>,
    pub(crate) plan: String,
    pub(crate) estimate: Option<f64>,
}

// Ek aggregate ka adhoora (partial) haal.
enum State {
    Count(i64),
    // sum aur avg ek hi haal: int alag (overflow pakadne ko), float alag.
    Sum {
        int: i128,
        float: Option<f64>,
        n: u64,
        avg: bool,
    },
    // min / max: `want` = naya tab rakho jab wo purane se itna ho.
    Best {
        value: Option<Datum>,
        want: Ordering,
    },
}

impl State {
    fn new(func: AggFn) -> Self {
        let sum = |avg| State::Sum {
            int: 0,
            float: None,
            n: 0,
            avg,
        };
        let best = |want| State::Best { value: None, want };
        match func {
            AggFn::Count => State::Count(0),
            AggFn::Sum => sum(false),
            AggFn::Avg => sum(true),
            AggFn::Min => best(Ordering::Less),
            AggFn::Max => best(Ordering::Greater),
        }
    }

    // Ek row ki value. `None` = `count(*)`. Lautata hai: state kitne bytes badi hui.
    fn update(&mut self, v: Option<&Datum>) -> usize {
        match (self, v) {
            (State::Count(n), v) if v != Some(&Datum::Null) => *n += 1,
            // i128 mein jodo: beech ka overflow asli overflow nahi (baad mein negative aa sakta hai)
            (State::Sum { int, n, .. }, Some(Datum::Int(i))) => {
                *int = int.saturating_add(i128::from(*i));
                *n += 1;
            }
            (State::Sum { float, n, .. }, Some(Datum::Float(f))) => {
                *float = Some(float.unwrap_or(0.0) + f);
                *n += 1;
            }
            // Null / missing, aur JSON ke object / array / vector: min-max mein nahi
            (State::Best { value, want }, Some(v))
                if !matches!(v, Datum::Null | Datum::Json(_) | Datum::Vector(_))
                    && value.as_ref().is_none_or(|b| value_cmp(v, b) == *want) =>
            {
                // naya "behtar" mila: sirf badhe hue bytes `work_mem` mein
                let old = value.as_ref().map_or(0, Datum::mem_bytes);
                *value = Some(v.clone());
                return v.mem_bytes().saturating_sub(old);
            }
            _ => {}
        }
        0
    }

    // Doosre partial ko isme milao.
    fn merge(&mut self, other: State) {
        match (self, other) {
            (State::Count(a), State::Count(b)) => *a += b,
            (
                State::Sum { int, float, n, .. },
                State::Sum {
                    int: i,
                    float: f,
                    n: m,
                    ..
                },
            ) => {
                *int = int.saturating_add(i);
                if let Some(f) = f {
                    *float = Some(float.unwrap_or(0.0) + f);
                }
                *n += m;
            }
            (me @ State::Best { .. }, State::Best { value: Some(v), .. }) => {
                me.update(Some(&v));
            }
            _ => {}
        }
    }

    fn finish(self) -> Result<Datum> {
        Ok(match self {
            State::Count(n) => Datum::Int(n),
            // ek bhi number nahi mila: sum / avg dono Null
            State::Sum { n: 0, .. } => Datum::Null,
            State::Sum { int, float, n, avg } => {
                // avg hamesha float; float mila to sum float; warna int (seema jaanch kar)
                if avg {
                    Datum::Float((int as f64 + float.unwrap_or(0.0)) / n as f64)
                } else if let Some(f) = float {
                    Datum::Float(int as f64 + f)
                } else {
                    Datum::Int(i64::try_from(int).map_err(|_| {
                        ExecError::BadValue("sum int ki seema se bahar (overflow)".into())
                    })?)
                }
            }
            State::Best { value, .. } => value.unwrap_or(Datum::Null),
        })
    }
}

// Sort / min / max ka order: Null sabse pehle, Int aur Float ek number line par, baaki type ke hisaab se.
fn value_cmp(a: &Datum, b: &Datum) -> Ordering {
    match (a, b) {
        (Datum::Int(x), Datum::Float(y)) => (*x as f64).total_cmp(y).then_with(|| a.cmp(b)),
        (Datum::Float(x), Datum::Int(y)) => x.total_cmp(&(*y as f64)).then_with(|| a.cmp(b)),
        _ => a.cmp(b),
    }
}

// Group key mein `1` aur `1.0` ek hi group (filter `==` bhi unhe barabar maanta hai).
fn group_value(v: &Datum) -> Datum {
    // 2^53 tak f64 har int sahi rakhta hai
    const EXACT: f64 = 9_007_199_254_740_992.0;
    match v {
        Datum::Float(f) if f.fract() == 0.0 && f.abs() <= EXACT => Datum::Int(*f as i64),
        other => other.clone(),
    }
}

// Row se path ki value; na ho to Null. JSON ke andar ka scalar apne asli type mein.
fn value_of(schema: &TableSchema, row: &[Datum], path: &JsonPath) -> Result<Datum> {
    let v = match path.as_column() {
        Some(name) => row_get(schema, row, name)?.unwrap_or(Datum::Null),
        None => row_path(schema, row, path).map_or(Datum::Null, |v| json_to_datum(&v)),
    };
    Ok(match v {
        Datum::Json(j) => json_to_datum(&j),
        other => other,
    })
}

// Path ek baar bitha diya: seedha column index se (naam har row par nahi dhoondte), baaki `value_of` se.
enum Slot<'q> {
    Column(usize),
    Path(&'q JsonPath),
}

impl<'q> Slot<'q> {
    fn of(schema: &TableSchema, path: &'q JsonPath) -> Self {
        let column = match path.as_column() {
            // document ke fields columns nahi hain
            Some(name) if schema.model != DataModel::Document => {
                schema.columns.iter().position(|c| c.name == name)
            }
            _ => None,
        };
        column.map_or(Slot::Path(path), Slot::Column)
    }

    // `value_of` jaisa hi jawab, par seedhe column ki value copy nahi hoti.
    fn read<'r>(&self, schema: &TableSchema, row: &'r [Datum]) -> Result<Cow<'r, Datum>> {
        Ok(match self {
            Slot::Column(i) => match &row[*i] {
                Datum::Json(j) => Cow::Owned(json_to_datum(j)),
                other => Cow::Borrowed(other),
            },
            Slot::Path(path) => Cow::Owned(value_of(schema, row, path)?),
        })
    }
}

// Ek sort key: (value, desc) list, aur aane ka number (barabari par pehle aaya pehle = stable).
struct SortKey(Vec<(Datum, bool)>, usize);

impl Ord for SortKey {
    fn cmp(&self, other: &Self) -> Ordering {
        for ((a, desc), (b, _)) in self.0.iter().zip(&other.0) {
            let o = value_cmp(a, b);
            let o = if *desc { o.reverse() } else { o };
            if o != Ordering::Equal {
                return o;
            }
        }
        self.1.cmp(&other.1)
    }
}
impl PartialOrd for SortKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for SortKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for SortKey {}

// Output rows jama karne wala: sort / top-n, aur `work_mem` ki ginti.
struct Collector {
    // `offset + limit` (`None` = sab).
    keep: Option<usize>,
    ordered: bool,
    kept: BTreeMap<SortKey, (usize, Vec<Datum>)>,
    seen: usize,
    held: usize,
    charged: usize,
}

impl Collector {
    fn new(ordered: bool, limit: Option<usize>, offset: usize) -> Self {
        Self {
            keep: limit.map(|l| l.saturating_add(offset)),
            ordered,
            kept: BTreeMap::new(),
            seen: 0,
            held: 0,
            charged: 0,
        }
    }

    // Aage ki rows bekaar? Sirf bina sort ke, limit poori hone par.
    fn is_full(&self) -> bool {
        !self.ordered && self.keep.is_some_and(|k| self.kept.len() >= k)
    }

    fn push(&mut self, key: Vec<(Datum, bool)>, row: Vec<Datum>, work: &mut WorkMem) -> Result<()> {
        let bytes =
            key.iter().map(|(d, _)| d.mem_bytes()).sum::<usize>() + Datum::row_mem_bytes(&row);
        self.kept.insert(SortKey(key, self.seen), (bytes, row));
        self.seen += 1;
        self.held += bytes;
        if self.keep.is_some_and(|k| self.kept.len() > k) {
            // sabse "bada" bahar: heap n se bada nahi hota
            if let Some((_, (b, _))) = self.kept.pop_last() {
                self.held -= b;
            }
        }
        // sirf ab tak ke sabse ooche paani ka charge
        if self.held > self.charged {
            work.charge(self.held - self.charged)?;
            self.charged = self.held;
        }
        Ok(())
    }

    fn finish(self, offset: usize) -> Vec<Vec<Datum>> {
        self.kept
            .into_values()
            .skip(offset)
            .map(|(_, row)| row)
            .collect()
    }
}

// Having ke liye ek group row ka view.
struct Named<'a> {
    names: &'a [(String, usize)],
    row: &'a [Datum],
}

impl RowView for Named<'_> {
    fn column(&self, col: &str) -> Result<Option<Datum>> {
        Ok(self
            .names
            .iter()
            .find(|(n, _)| n == col)
            .map(|&(_, i)| self.row[i].clone()))
    }
    fn path(&self, _: &JsonPath) -> Option<std::borrow::Cow<'_, serde_json::Value>> {
        None
    }
}

// Path is table par chalta hai? Lautata hai: seedhe column ka type (relational / wide).
fn check(schema: &TableSchema, path: &JsonPath) -> Result<Option<ColType>> {
    if let Some(name) = path.as_column() {
        // document mein koi bhi field
        if schema.model == DataModel::Document {
            return Ok(None);
        }
        return match schema.columns.iter().find(|c| c.name == name) {
            Some(c) => Ok(Some(c.ty)),
            None => Err(ExecError::NoSuchColumn {
                table: schema.name.clone(),
                column: name.to_string(),
            }),
        };
    }
    check_path(schema, path)?;
    Ok(None)
}

// Function is column type par chalta hai?
fn check_call(schema: &TableSchema, func: AggFn, path: Option<&JsonPath>) -> Result<()> {
    let Some(path) = path else { return Ok(()) };
    let Some(ty) = check(schema, path)? else {
        return Ok(());
    };
    let ok = match func {
        AggFn::Count => true,
        AggFn::Sum | AggFn::Avg => matches!(ty, ColType::Int | ColType::Float),
        AggFn::Min | AggFn::Max => !matches!(ty, ColType::Json | ColType::Vector { .. }),
    };
    if ok {
        Ok(())
    } else {
        Err(ExecError::BadValue(format!(
            "`{}` par ye aggregate nahi chalta",
            path.root()
        )))
    }
}

// Kya query mein grouping / aggregate hai?
fn is_grouped(q: &AggQuery) -> bool {
    let call = |i: &AggItem| matches!(i.expr, AggExpr::Call { .. });
    !q.group.is_empty()
        || q.having.is_some()
        || q.items.iter().any(call)
        || q.order.iter().any(|o| call(&o.item))
}

// Plan ke naam par baaki stages lapeto.
fn wrap(mut plan: String, q: &AggQuery) -> String {
    let mut add = |op: &str| plan = format!("{op}({plan})");
    if q.having.is_some() {
        add("Having");
    }
    match (q.order.is_empty(), q.limit) {
        (false, Some(_)) => add("TopN"),
        (false, None) => add("Sort"),
        (true, Some(_)) => add("Limit"),
        (true, None) => {}
    }
    if q.offset > 0 {
        add("Offset");
    }
    plan
}

// Group query ka tayyar dhancha: andar ki row = [group values.., aggregate values..].
struct Shape {
    // Alag-alag aggregate calls.
    calls: Vec<(AggFn, Option<JsonPath>)>,
    // Naam -> andar ki row ka index (having ke liye).
    names: Vec<(String, usize)>,
    // Output column -> andar ka index.
    output: Vec<usize>,
    // Sort key -> (andar ka index, desc).
    order: Vec<(usize, bool)>,
}

fn shape(schema: &TableSchema, q: &AggQuery) -> Result<Shape> {
    if q.items.is_empty() {
        return Err(ExecError::Unsupported(
            "group / aggregate ke saath star nahi: columns likho".into(),
        ));
    }
    for key in &q.group {
        check(schema, &key.path)?;
    }
    let groups = q.group.len();
    let mut s = Shape {
        calls: Vec::new(),
        names: q
            .group
            .iter()
            .enumerate()
            .map(|(i, g)| (g.name.clone(), i))
            .collect(),
        output: Vec::new(),
        order: Vec::new(),
    };
    // term ka andar wala index; naya call ho to jodo
    let index = |s: &mut Shape, item: &AggItem| -> Result<usize> {
        match &item.expr {
            AggExpr::Path(p) => q.group.iter().position(|g| &g.path == p).ok_or_else(|| {
                ExecError::BadValue(format!(
                    "`{}` group key nahi hai (ya aggregate mein lo)",
                    item.name
                ))
            }),
            AggExpr::Call { func, path } => {
                check_call(schema, *func, path.as_ref())?;
                let call = (*func, path.clone());
                let at = s.calls.iter().position(|c| *c == call).unwrap_or_else(|| {
                    s.calls.push(call);
                    s.calls.len() - 1
                });
                Ok(groups + at)
            }
        }
    };
    for item in &q.items {
        let i = index(&mut s, item)?;
        s.output.push(i);
        s.names.push((item.name.clone(), i));
    }
    for item in &q.having_calls {
        let i = index(&mut s, item)?;
        s.names.push((item.name.clone(), i));
    }
    for o in &q.order {
        // pehle alias / output naam, phir group key ya naya call
        let alias = matches!(o.item.expr, AggExpr::Path(_))
            .then(|| q.items.iter().position(|i| i.name == o.item.name))
            .flatten();
        let i = match alias {
            Some(at) => s.output[at],
            None => index(&mut s, &o.item)?,
        };
        s.order.push((i, o.desc));
    }
    if let Some(having) = &q.having {
        let mut used = Vec::new();
        columns(having, &mut used);
        if let Some(bad) = used.iter().find(|u| !s.names.iter().any(|(n, _)| n == *u)) {
            return Err(ExecError::BadValue(format!(
                "having mein `{bad}`: na group key, na alias, na aggregate"
            )));
        }
    }
    Ok(s)
}

// Ek group ka partial: dikhane wali key values aur har call ka haal.
type Partial = (Vec<Datum>, Vec<State>);

fn new_partial(shape: &Shape, key: Vec<Datum>) -> Partial {
    let states = shape.calls.iter().map(|(f, _)| State::new(*f)).collect();
    (key, states)
}

// Final stage: partial -> (having) -> sort key + output row.
fn emit(
    shape: &Shape,
    having: Option<&Expr>,
    (mut row, partial): Partial,
    out: &mut Collector,
    work: &mut WorkMem,
) -> Result<()> {
    // ek node par ek hi partial: khaali final mein merge = Final(Partial(x))
    for (&(func, _), part) in shape.calls.iter().zip(partial) {
        let mut total = State::new(func);
        total.merge(part);
        row.push(total.finish()?);
    }
    if let Some(having) = having {
        let view = Named {
            names: &shape.names,
            row: &row,
        };
        if !eval(having, &view, false)? {
            return Ok(());
        }
    }
    let key = shape
        .order
        .iter()
        .map(|&(i, desc)| (row[i].clone(), desc))
        .collect();
    let values = shape.output.iter().map(|&i| row[i].clone()).collect();
    out.push(key, values, work)
}

impl Executor {
    /// `AggQuery` chalao.
    pub(crate) fn aggregate(
        &self,
        txn: &ModelTxn,
        q: &AggQuery,
        work: &mut WorkMem,
    ) -> Result<Output> {
        let schema = self.table_of(txn, &q.table)?;
        if is_grouped(q) {
            self.grouped(txn, &schema, q, work)
        } else {
            self.ungrouped(txn, &schema, q, work)
        }
    }

    // Bina grouping: offset, alias ya nested path par sort wala fetch.
    fn ungrouped(
        &self,
        txn: &ModelTxn,
        schema: &TableSchema,
        q: &AggQuery,
        work: &mut WorkMem,
    ) -> Result<Output> {
        // projection: (naam, path)
        let items: Vec<(String, JsonPath)> = if q.items.is_empty() {
            out_columns(schema)
                .into_iter()
                .map(|c| (c.clone(), JsonPath::key(c)))
                .collect()
        } else {
            q.items
                .iter()
                .filter_map(|i| match &i.expr {
                    AggExpr::Path(p) => Some((i.name.clone(), p.clone())),
                    AggExpr::Call { .. } => None,
                })
                .collect()
        };
        // alias ho to uska asli path
        let order: Vec<(JsonPath, bool)> = q
            .order
            .iter()
            .filter_map(|o| match &o.item.expr {
                AggExpr::Path(p) => {
                    let alias = items.iter().find(|(n, _)| *n == o.item.name);
                    Some((alias.map_or(p, |(_, a)| a).clone(), o.desc))
                }
                AggExpr::Call { .. } => None,
            })
            .collect();
        for path in items
            .iter()
            .map(|(_, p)| p)
            .chain(order.iter().map(|o| &o.0))
        {
            check(schema, path)?;
        }
        // seedhe columns par sort ho to planner (index order / top-n) hi sambhale
        let native: Option<Vec<OrderKey>> = order
            .iter()
            .map(|(p, desc)| {
                p.as_column().map(|c| OrderKey {
                    col: c.to_string(),
                    desc: *desc,
                })
            })
            .collect();
        let filter = q.filter.as_ref();
        let keep = q.limit.map(|l| l.saturating_add(q.offset));
        let (plan_keys, plan_limit) = match &native {
            Some(keys) => (keys.as_slice(), keep),
            None => (&[][..], None),
        };
        let plan = self.plan_select(schema, filter, plan_keys, plan_limit)?;
        // planner ne sort kar diya ho to collector ko sirf offset / limit dekhna hai
        let ordered = native.is_none();
        let mut out = Collector::new(ordered, q.limit, q.offset);
        // sort ke columns bhi: `ordered` mein collector unhe row se hi padhta hai
        let paths = items.iter().map(|(_, p)| p);
        let used: Vec<&str> = paths
            .chain(order.iter().map(|(p, _)| p))
            .map(JsonPath::root)
            .collect();
        let need = Need::columns(&used);
        let mut rows = self.pipeline(txn, schema, &plan, filter, None, plan_limit, need, work)?;
        while !out.is_full() {
            let Some(item) = rows.next() else { break };
            let (_, row) = item?;
            let key = if ordered {
                order
                    .iter()
                    .map(|(p, desc)| Ok((value_of(schema, &row, p)?, *desc)))
                    .collect::<Result<Vec<_>>>()?
            } else {
                Vec::new()
            };
            let values = items
                .iter()
                .map(|(_, p)| match p.as_column() {
                    // seedha column apne type mein hi (json column json hi rahe)
                    Some(c) => Ok(row_get(schema, &row, c)?.unwrap_or(Datum::Null)),
                    None => value_of(schema, &row, p),
                })
                .collect::<Result<Vec<_>>>()?;
            out.push(key, values, work)?;
        }
        let estimate = self.db().table_stats(schema).map(|s| {
            let rows = crate::cost::estimate_rows(schema, &s, filter) - q.offset as f64;
            rows.max(0.0).min(q.limit.map_or(f64::MAX, |l| l as f64))
        });
        let source = plan.describe_limited(plan_limit);
        // planner ke sort ko dobara `Sort(..)` mat likho
        let plan = if ordered {
            wrap(source, q)
        } else {
            let mut plan = source;
            if q.limit.is_some() {
                plan = format!("Limit({plan})");
            }
            if q.offset > 0 {
                plan = format!("Offset({plan})");
            }
            plan
        };
        Ok(Output {
            cols: items.into_iter().map(|(n, _)| n).collect(),
            rows: out.finish(q.offset),
            plan,
            estimate,
        })
    }

    // Group / aggregate wali query.
    fn grouped(
        &self,
        txn: &ModelTxn,
        schema: &TableSchema,
        q: &AggQuery,
        work: &mut WorkMem,
    ) -> Result<Output> {
        let shape = shape(schema, q)?;
        let filter = q.filter.as_ref();
        let having = q.having.as_ref();
        let mut out = Collector::new(!q.order.is_empty(), q.limit, q.offset);

        // Group columns index order mein mil sakte hain? Float nahi: -0.0 / 0.0 index mein alag jagah ho sakte hain.
        let keys: Option<Vec<OrderKey>> = q
            .group
            .iter()
            .map(|g| {
                let name = g.path.as_column()?;
                let col = schema.columns.iter().find(|c| c.name == name)?;
                (schema.model != DataModel::Document
                    && col.ty.is_keyable()
                    && col.ty != ColType::Float)
                    .then(|| OrderKey {
                        col: name.to_string(),
                        desc: false,
                    })
            })
            .collect();
        // Group key par `order by` maan kar plan: planner ko sort lagana pade to sort ke bajaye hash.
        let ordered_by_group = keys.is_some() && !q.group.is_empty();
        let keys = keys.unwrap_or_default();
        let (plan, streaming) = match self.plan_select(schema, filter, &keys, None)? {
            Plan::Sorted { source, .. } => (*source, false),
            plan => (plan, ordered_by_group),
        };

        // `count(*)` akela, bina filter: sirf keys gino, values decode mat karo.
        let count_only = q.group.is_empty()
            && filter.is_none()
            && schema.model != DataModel::WideColumn
            && shape.calls.iter().all(|c| *c == (AggFn::Count, None));
        let stage = if count_only {
            let n = txn.count_rows(schema)?;
            self.note_scanned(n);
            let states = shape
                .calls
                .iter()
                .map(|_| State::Count(i64::try_from(n).unwrap_or(i64::MAX)))
                .collect();
            emit(&shape, having, (Vec::new(), states), &mut out, work)?;
            "CountKeys"
        } else {
            // group keys aur aggregate ke arguments ke alawa koi column nahi padha jaata
            let calls = shape.calls.iter().filter_map(|(_, path)| path.as_ref());
            let used: Vec<&str> = q
                .group
                .iter()
                .map(|g| &g.path)
                .chain(calls)
                .map(JsonPath::root)
                .collect();
            let need = Need::columns(&used);
            let spare = need.spare.clone();
            let mut rows = self.pipeline(txn, schema, &plan, filter, None, None, need, work)?;
            // har row par naam dhoondne ke bajaye path yahan ek hi baar bithao
            let group_slots: Vec<Slot> =
                q.group.iter().map(|g| Slot::of(schema, &g.path)).collect();
            let call_slots: Vec<Option<Slot>> = shape
                .calls
                .iter()
                .map(|(_, p)| p.as_ref().map(|p| Slot::of(schema, p)))
                .collect();
            // ek hi buffer: naya group mile tabhi iski copy banti hai
            let mut key: Vec<Datum> = Vec::new();
            // hash: saare groups; stream: sirf abhi wala
            let mut groups: BTreeMap<Vec<Datum>, Partial> = BTreeMap::new();
            let mut current: Option<(Vec<Datum>, Partial)> = None;
            // bina group ke hamesha theek ek group, khaali table par bhi (count = 0)
            if q.group.is_empty() {
                groups.insert(Vec::new(), new_partial(&shape, Vec::new()));
            }
            // pehle "bhar gaya?" poochho, phir agli row padho: ek bhi faltu row nahi
            while !out.is_full() {
                let Some(item) = rows.next() else { break };
                let (_, row) = item?;
                key.clear();
                for slot in &group_slots {
                    key.push(group_value(&*slot.read(schema, &row)?));
                }
                let shown = || -> Result<Vec<Datum>> {
                    let read = |s: &Slot| s.read(schema, &row).map(Cow::into_owned);
                    group_slots.iter().map(read).collect()
                };
                let partial = if streaming {
                    if current.as_ref().is_none_or(|(k, _)| *k != key) {
                        // pichhla group poora: aage bhejo
                        if let Some((_, done)) = current.take() {
                            emit(&shape, having, done, &mut out, work)?;
                        }
                        current = Some((key.clone(), new_partial(&shape, shown()?)));
                    }
                    current.as_mut().map(|(_, p)| p)
                } else {
                    if !groups.contains_key(&key) {
                        let shown = shown()?;
                        work.charge(
                            Datum::row_mem_bytes(&key)
                                + Datum::row_mem_bytes(&shown)
                                + shape.calls.len() * std::mem::size_of::<State>(),
                        )?;
                        groups.insert(key.clone(), new_partial(&shape, shown));
                    }
                    groups.get_mut(&key)
                };
                let Some((_, states)) = partial else { continue };
                let mut grew = 0;
                for (state, slot) in states.iter_mut().zip(&call_slots) {
                    let value = match slot {
                        Some(s) => Some(s.read(schema, &row)?),
                        None => None,
                    };
                    grew += state.update(value.as_deref());
                }
                if grew > 0 {
                    work.charge(grew)?;
                }
                // row ka kaam khatam: buffer scan ko wapas
                spare.set(row);
            }
            let rest = current.map(|(_, p)| p).into_iter();
            for partial in rest.chain(groups.into_values()) {
                if out.is_full() {
                    break;
                }
                emit(&shape, having, partial, &mut out, work)?;
            }
            if q.group.is_empty() {
                "Aggregate"
            } else if streaming {
                "StreamAgg"
            } else {
                "HashAgg"
            }
        };
        let source = plan.describe();
        Ok(Output {
            cols: q.items.iter().map(|i| i.name.clone()).collect(),
            rows: out.finish(q.offset),
            plan: wrap(format!("{stage}({source})"), q),
            // bina group ke ek hi row; groups ki ginti ka andaaza abhi nahi
            estimate: q.group.is_empty().then_some(1.0),
        })
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn run(func: AggFn, parts: &[&[Datum]]) -> Datum {
        let mut total = State::new(func);
        for part in parts {
            let mut p = State::new(func);
            for v in *part {
                p.update(Some(v));
            }
            total.merge(p);
        }
        total.finish().unwrap()
    }

    proptest! {
        // Data ko kahin se bhi do tukdon mein baanto: partial merge = poora ek saath (sharding ka wada).
        #[test]
        fn merged_partials_equal_a_single_pass(
            values in prop::collection::vec(prop_oneof![
                (-100i64..100).prop_map(Datum::Int),
                Just(Datum::Null),
                (-8i32..8).prop_map(|i| Datum::Float(f64::from(i) / 4.0)),
            ], 0..40),
            cut in 0usize..40,
        ) {
            let (a, b) = values.split_at(cut.min(values.len()));
            for func in [AggFn::Count, AggFn::Sum, AggFn::Avg, AggFn::Min, AggFn::Max] {
                prop_assert_eq!(run(func, &[a, b]), run(func, &[&values]), "{:?}", func);
            }
        }
    }
}
