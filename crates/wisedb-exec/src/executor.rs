//! `Executor`: `Op` ko chalata hai. Har statement ek transaction mein chalta hai: session mein `Begin` se khuli ho
//! to wahi, warna auto-commit (nayi transaction, statement, commit).
//!
//! Planner (chhota, niyam-adharit): relational Fetch mein primary key equality -> seedha `get_row`; indexed column
//! par equality -> index lookup; warna scan. Poora `Expr` hamesha candidates par dobara lagta hai, to planner sirf
//! "kitni rows padhni" tay karta hai, "kaun si sahi hain" nahi.

use std::sync::Arc;

use serde_json::Value;
use wisedb_lang::{Expr, IndexKind, KeySpec, Op, Projection};
use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, Filter, HnswSettings, HybridOptions, HybridStrategy,
    Metric, ModelDb, ModelTxn, TableSchema, VectorColDef,
};

use crate::applier::{Applier, LocalApplier};
use crate::error::{ExecError, Result};
use crate::eval::{columns as expr_columns, eq_conjuncts, eval, json_to_datum};
use crate::session::{QueryResult, Session};

/// Jab index par `ef` nahi diya: search ka default beam.
const DEFAULT_EF: usize = 64;

/// Ops chalane wala. Stateless: sab halat `Session` aur database mein hai, to ek executor kai sessions ke liye chalta hai.
pub struct Executor {
    db: Arc<ModelDb>,
    applier: Box<dyn Applier>,
    /// Naye vector column ka metric (`CreateTable` mein metric likhne ka tareeka abhi nahi).
    default_metric: Metric,
}

impl Executor {
    /// `db` par executor, seedha (local) commit ke saath, vector metric Cosine.
    pub fn new(db: Arc<ModelDb>) -> Self {
        Self::with_applier(db, Box::new(LocalApplier))
    }

    /// Apne `Applier` ke saath (jaise Raft).
    pub fn with_applier(db: Arc<ModelDb>, applier: Box<dyn Applier>) -> Self {
        Self {
            db,
            applier,
            default_metric: Metric::Cosine,
        }
    }

    /// Naye vector columns ka metric badlo.
    pub fn with_default_metric(mut self, metric: Metric) -> Self {
        self.default_metric = metric;
        self
    }

    /// `op` chalao. Transaction ke niyam:
    /// - `Begin`/`Commit`/`Rollback`/`SetConsistency`: session par asar.
    /// - baaki: session ki transaction mein, ya (na ho to) auto-commit. Khuli transaction mein statement fail ho to
    ///   transaction khuli rehti hai (uska adha likha hissa bhi); `Rollback` karna user ka kaam hai.
    pub fn execute(&self, session: &mut Session, op: Op) -> Result<QueryResult> {
        match op {
            Op::Begin => {
                if session.txn.is_some() {
                    return Err(ExecError::TransactionOpen);
                }
                session.txn = Some(self.db.begin());
                session.txn_started = Some(std::time::Instant::now());
                Ok(QueryResult::Ok)
            }
            Op::Commit => {
                let txn = session.txn.take().ok_or(ExecError::NoTransaction)?;
                self.applier.commit(txn)?;
                Ok(QueryResult::Ok)
            }
            Op::Rollback => {
                session
                    .txn
                    .take()
                    .ok_or(ExecError::NoTransaction)?
                    .rollback();
                Ok(QueryResult::Ok)
            }
            Op::SetConsistency(level) => {
                session.consistency = Some(level);
                Ok(QueryResult::Ok)
            }
            op => {
                // Server ki per-request seemayein (deadline: scan beech mein rukta hai; max_rows: bada nateeja error).
                let limits = session.limits;
                if let Some(txn) = session.txn.as_mut() {
                    txn.set_deadline(limits.deadline);
                    let out = self.run(txn, op)?;
                    check_rows(&out, limits.max_rows)?;
                    return Ok(out);
                }
                // Auto-commit: error par txn drop = rollback.
                let mut txn = self.db.begin();
                txn.set_deadline(limits.deadline);
                let out = self.run(&mut txn, op)?;
                // Commit se PEHLE: bade nateeje wala statement kuch likhta bhi nahi.
                check_rows(&out, limits.max_rows)?;
                self.applier.commit(txn)?;
                Ok(out)
            }
        }
    }

    /// Neeche ka database (snapshot dump/restore, Raft ke liye).
    pub fn db(&self) -> &Arc<ModelDb> {
        &self.db
    }

    /// `ops` ko **ek hi transaction** mein chalao: sab hon ya kuch nahi. `meta` keys usi commit mein likhi jaati hain
    /// (Raft ka "ye entry apply ho gayi" marker data ke saath atomic rahe, warna crash par double-apply ho sakta hai).
    /// Control ops (`Begin` wagairah) yahan nahi chalte. Koi op fail ho to transaction drop = kuch nahi likha.
    pub fn execute_atomic(
        &self,
        ops: Vec<Op>,
        meta: &[(Vec<u8>, Vec<u8>)],
    ) -> Result<Vec<QueryResult>> {
        let mut txn = self.db.begin();
        let mut out = Vec::with_capacity(ops.len());
        for op in ops {
            if matches!(
                op,
                Op::Begin
                    | Op::Commit
                    | Op::Rollback
                    | Op::SetConsistency(_)
                    | Op::AdminAddNode { .. }
                    | Op::AdminRemoveNode { .. }
                    | Op::AdminStatus
            ) {
                return Err(ExecError::Unsupported(
                    "atomic batch mein control op nahi chalta".into(),
                ));
            }
            out.push(self.run(&mut txn, op)?);
        }
        for (k, v) in meta {
            txn.meta_put(k, v)?;
        }
        self.applier.commit(txn)?;
        Ok(out)
    }

    /// Sirf `meta` keys likho (jab entry ka asar nahi hua, par apply hui maani jaaye).
    pub fn write_meta(&self, meta: &[(Vec<u8>, Vec<u8>)]) -> Result<()> {
        let mut txn = self.db.begin();
        for (k, v) in meta {
            txn.meta_put(k, v)?;
        }
        self.applier.commit(txn)?;
        Ok(())
    }

    fn table(&self, txn: &ModelTxn, name: &str) -> Result<TableSchema> {
        txn.get_table(name)?
            .ok_or_else(|| ExecError::NoSuchTable(name.to_string()))
    }

    fn run(&self, txn: &mut ModelTxn, op: Op) -> Result<QueryResult> {
        match op {
            Op::CreateTable {
                name,
                model,
                cols,
                keys,
            } => {
                let schema = self.build_schema(name, model, cols, &keys)?;
                txn.create_table(schema)?;
                Ok(QueryResult::Ok)
            }
            Op::DropTable { name } => {
                if txn.get_table(&name)?.is_none() {
                    return Err(ExecError::NoSuchTable(name));
                }
                txn.drop_table(&name)?;
                Ok(QueryResult::Ok)
            }
            Op::CreateIndex { table, col, kind } => {
                match kind {
                    // Index ka naam = column ka naam.
                    IndexKind::Secondary => {
                        self.table(txn, &table)?;
                        txn.create_index(&table, &col, &col)?;
                    }
                    IndexKind::Hnsw { m, ef } => {
                        self.table(txn, &table)?;
                        txn.enable_ann(&table, &col, HnswSettings { m, ef })?;
                    }
                }
                Ok(QueryResult::Ok)
            }
            Op::Insert { table, cols, rows } => {
                let schema = self.table(txn, &table)?;
                self.insert(txn, &schema, &cols, rows)
            }
            Op::Fetch {
                table,
                cols,
                filter,
                limit,
            } => {
                let schema = self.table(txn, &table)?;
                let rows = self.select(txn, &schema, filter.as_ref(), limit)?;
                let names = out_columns(&schema);
                let (cols, rows) = project(&schema, &names, rows, &cols)?;
                Ok(QueryResult::Rows { cols, rows })
            }
            Op::Remove { table, filter } => {
                let schema = self.table(txn, &table)?;
                let rows = self.select(txn, &schema, Some(&filter), None)?;
                for row in &rows {
                    self.delete(txn, &schema, row)?;
                }
                Ok(QueryResult::Affected(rows.len()))
            }
            Op::Modify { table, set, filter } => {
                let schema = self.table(txn, &table)?;
                self.modify(txn, &schema, &set, &filter)
            }
            Op::Nearest {
                table,
                col,
                query,
                k,
                filter,
            } => {
                let schema = self.table(txn, &table)?;
                self.nearest(txn, &schema, &col, &query, k, filter.as_ref())
            }
            Op::PutKv { key, value } => {
                txn.kv_put(&key, &value)?;
                Ok(QueryResult::Ok)
            }
            Op::GetKv { key } => Ok(QueryResult::Value(txn.kv_get(&key)?)),
            // Ye chaaron `execute` mein pehle hi sambhal liye jaate hain.
            Op::Begin | Op::Commit | Op::Rollback | Op::SetConsistency(_) => {
                Err(ExecError::Unsupported("control op run() mein".into()))
            }
            // Admin ops cluster server (Raft node) ka kaam hain; akela executor unhe nahi chala sakta.
            Op::AdminAddNode { .. } | Op::AdminRemoveNode { .. } | Op::AdminStatus => Err(
                ExecError::Unsupported("admin command sirf cluster mode mein chalta hai".into()),
            ),
        }
    }

    // ---- CreateTable
    fn build_schema(
        &self,
        name: String,
        model: DataModel,
        cols: Vec<ColumnDef>,
        keys: &KeySpec,
    ) -> Result<TableSchema> {
        let idx = |names: &[String]| -> Result<Vec<usize>> {
            names
                .iter()
                .map(|n| {
                    cols.iter().position(|c| &c.name == n).ok_or_else(|| {
                        ExecError::BadValue(format!("key column `{n}` columns mein nahi"))
                    })
                })
                .collect()
        };
        let (primary_key, partition_key, clustering_key) = match model {
            DataModel::Relational => (idx(&keys.primary)?, vec![], vec![]),
            DataModel::WideColumn => (vec![], idx(&keys.partition)?, idx(&keys.clustering)?),
            DataModel::Document => (vec![], vec![], vec![]),
        };
        // Vector columns relational table par hi (model validate wahi tay karta hai).
        let vector_cols = cols
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match c.ty {
                ColType::Vector { dim } => Some(VectorColDef {
                    col: i,
                    dim,
                    metric: self.default_metric,
                    index_id: 0,
                    hnsw: None,
                }),
                _ => None,
            })
            .collect();
        let clustering_desc = vec![false; clustering_key.len()];
        Ok(TableSchema {
            id: 0,
            name,
            model,
            columns: cols,
            primary_key,
            partition_key,
            clustering_key,
            vector_cols,
            indexes: vec![],
            clustering_desc,
        })
    }

    // ---- Insert
    fn insert(
        &self,
        txn: &mut ModelTxn,
        schema: &TableSchema,
        cols: &[String],
        rows: Vec<Vec<Datum>>,
    ) -> Result<QueryResult> {
        let n = rows.len();
        if schema.model == DataModel::Document {
            return self.insert_docs(txn, schema, cols, rows);
        }
        let idx = column_indices(schema, cols)?;
        for row in rows {
            if row.len() != cols.len() {
                return Err(ExecError::BadValue(format!(
                    "{} column diye, row mein {} value",
                    cols.len(),
                    row.len()
                )));
            }
            // Schema ke order mein poori row; jo diya nahi wo Null (nullable check model karta hai).
            let mut full = vec![Datum::Null; schema.columns.len()];
            for (&i, v) in idx.iter().zip(row) {
                full[i] = coerce(&schema.columns[i], v)?;
            }
            match schema.model {
                DataModel::Relational => txn.insert_row(schema, full)?,
                _ => {
                    let part = pick(&full, &schema.partition_key);
                    let clust = pick(&full, &schema.clustering_key);
                    let cells: Vec<(&str, Datum)> = (0..full.len())
                        // Sirf diye hue cells (wide-column mein Null cell nahi hota: na diya = hai hi nahi).
                        .filter(|i| {
                            idx.contains(i)
                                && !schema.partition_key.contains(i)
                                && !schema.clustering_key.contains(i)
                        })
                        .map(|i| (schema.columns[i].name.as_str(), full[i].clone()))
                        .collect();
                    // Key columns diye hi hone chahiye (Null key bekaar).
                    for &k in schema.partition_key.iter().chain(&schema.clustering_key) {
                        if !idx.contains(&k) {
                            return Err(ExecError::BadValue(format!(
                                "key column `{}` dena zaroori hai",
                                schema.columns[k].name
                            )));
                        }
                    }
                    txn.put_cells(schema, &part, &clust, &cells)?;
                }
            }
        }
        Ok(QueryResult::Affected(n))
    }

    // Document: (id, doc) do columns. `doc` Text mein JSON ya seedha Json.
    fn insert_docs(
        &self,
        txn: &mut ModelTxn,
        schema: &TableSchema,
        cols: &[String],
        rows: Vec<Vec<Datum>>,
    ) -> Result<QueryResult> {
        let pos = |name: &str| cols.iter().position(|c| c == name);
        let (Some(ip), Some(dp), 2) = (pos("id"), pos("doc"), cols.len()) else {
            return Err(ExecError::BadValue(
                "document insert mein columns `id` aur `doc` hone chahiye".into(),
            ));
        };
        let n = rows.len();
        for row in rows {
            if row.len() != 2 {
                return Err(ExecError::BadValue("row mein 2 values chahiye".into()));
            }
            let doc = match &row[dp] {
                Datum::Json(v) => v.clone(),
                Datum::Text(s) => serde_json::from_str(s)
                    .map_err(|e| ExecError::BadValue(format!("doc JSON nahi hai: {e}")))?,
                other => {
                    return Err(ExecError::BadValue(format!(
                        "doc Text/Json hona chahiye, {} mila",
                        other.type_name()
                    )))
                }
            };
            txn.put_doc(schema, &row[ip], &doc)?;
        }
        Ok(QueryResult::Affected(n))
    }

    // ---- row chunna (relational / wide / document). Rows hamesha `out_columns` ke order mein.
    fn select(
        &self,
        txn: &ModelTxn,
        schema: &TableSchema,
        filter: Option<&Expr>,
        limit: Option<usize>,
    ) -> Result<Vec<Vec<Datum>>> {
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
        let mut eqs = Vec::new();
        if let Some(f) = filter {
            eq_conjuncts(f, &mut eqs);
        }
        let eq_of = |col: &str| eqs.iter().find(|(c, _)| c == col).map(|(_, v)| v.clone());
        let mut cand: Vec<Vec<Datum>> = match schema.model {
            DataModel::Relational => {
                let pk: Option<Vec<Datum>> = schema
                    .primary_key
                    .iter()
                    .map(|&i| {
                        eq_of(&schema.columns[i].name)
                            .map(|v| coerce(&schema.columns[i], v))
                            .transpose()
                    })
                    .collect::<Result<Option<Vec<_>>>>()?;
                if let Some(pk) = pk {
                    txn.get_row(schema, &pk)?.into_iter().collect()
                } else if let Some((ix, v)) = schema
                    .indexes
                    .iter()
                    .find_map(|ix| eq_of(&schema.columns[ix.col].name).map(|v| (ix, (ix.col, v))))
                {
                    let value = coerce(&schema.columns[v.0], v.1)?;
                    txn.find_by_index(schema, &ix.name, &value)?
                } else {
                    txn.scan_rows(schema, None)?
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
                txn.scan_partition(schema, &part, None)?
                    .into_iter()
                    .map(|wr| {
                        let mut row = vec![Datum::Null; schema.columns.len()];
                        for (&i, v) in schema.partition_key.iter().zip(&part) {
                            row[i] = v.clone();
                        }
                        for (&i, v) in schema.clustering_key.iter().zip(wr.clustering) {
                            row[i] = v;
                        }
                        for (name, v) in wr.cells {
                            if let Some(i) = schema.columns.iter().position(|c| c.name == name) {
                                row[i] = v;
                            }
                        }
                        row
                    })
                    .collect()
            }
            DataModel::Document => {
                let docs = match eq_of("id") {
                    Some(id) => txn
                        .get_doc(schema, &id)?
                        .map(|d| vec![(id, d)])
                        .unwrap_or_default(),
                    None => txn.scan_docs(schema, None)?,
                };
                docs.into_iter()
                    .map(|(id, d)| vec![id, Datum::Json(d)])
                    .collect()
            }
        };
        if let Some(f) = filter {
            let strict = schema.model != DataModel::Document;
            let mut kept = Vec::with_capacity(cand.len());
            for row in cand {
                let get = |c: &str| row_get(schema, &row, c);
                if eval(f, &get, strict)? {
                    kept.push(row);
                }
            }
            cand = kept;
        }
        if let Some(l) = limit {
            cand.truncate(l);
        }
        Ok(cand)
    }

    fn delete(&self, txn: &mut ModelTxn, schema: &TableSchema, row: &[Datum]) -> Result<()> {
        match schema.model {
            DataModel::Relational => {
                txn.delete_row(schema, &pick(row, &schema.primary_key))?;
            }
            DataModel::WideColumn => {
                txn.delete_wide_row(
                    schema,
                    &pick(row, &schema.partition_key),
                    &pick(row, &schema.clustering_key),
                )?;
            }
            DataModel::Document => {
                txn.delete_doc(schema, &row[0])?;
            }
        }
        Ok(())
    }

    fn modify(
        &self,
        txn: &mut ModelTxn,
        schema: &TableSchema,
        set: &[(String, Datum)],
        filter: &Expr,
    ) -> Result<QueryResult> {
        if schema.model == DataModel::Document {
            return Err(ExecError::Unsupported(
                "document modify (poora doc dobara insert karo)".into(),
            ));
        }
        let mut changes = Vec::new();
        for (name, v) in set {
            let i = schema
                .columns
                .iter()
                .position(|c| &c.name == name)
                .ok_or_else(|| ExecError::NoSuchColumn {
                    table: schema.name.clone(),
                    column: name.clone(),
                })?;
            let is_key = schema.primary_key.contains(&i)
                || schema.partition_key.contains(&i)
                || schema.clustering_key.contains(&i);
            if is_key {
                return Err(ExecError::BadValue(format!(
                    "key column `{name}` badla nahi ja sakta"
                )));
            }
            changes.push((i, coerce(&schema.columns[i], v.clone())?));
        }
        let rows = self.select(txn, schema, Some(filter), None)?;
        let n = rows.len();
        for mut row in rows {
            for (i, v) in &changes {
                row[*i] = v.clone();
            }
            if schema.model == DataModel::Relational {
                txn.upsert_row(schema, row)?;
            } else {
                let cells: Vec<(&str, Datum)> = changes
                    .iter()
                    .map(|(i, _)| (schema.columns[*i].name.as_str(), row[*i].clone()))
                    .collect();
                txn.put_cells(
                    schema,
                    &pick(&row, &schema.partition_key),
                    &pick(&row, &schema.clustering_key),
                    &cells,
                )?;
            }
        }
        Ok(QueryResult::Affected(n))
    }

    // ---- Nearest: ANN (agar index bana) ya exact; filter ho to hybrid.
    fn nearest(
        &self,
        txn: &ModelTxn,
        schema: &TableSchema,
        col: &str,
        query: &[f32],
        k: usize,
        filter: Option<&Expr>,
    ) -> Result<QueryResult> {
        if schema.model != DataModel::Relational {
            return Err(ExecError::Unsupported(
                "nearest sirf relational table ke vector column par".into(),
            ));
        }
        let ci = schema
            .columns
            .iter()
            .position(|c| c.name == col)
            .ok_or_else(|| ExecError::NoSuchColumn {
                table: schema.name.clone(),
                column: col.to_string(),
            })?;
        let vc = schema
            .vector_cols
            .iter()
            .find(|v| v.col == ci)
            .ok_or_else(|| ExecError::BadValue(format!("`{col}` vector column nahi")))?;
        let ef = vc.hnsw.and_then(|h| h.ef).unwrap_or(DEFAULT_EF);
        let cols = schema.columns.iter().map(|c| c.name.clone()).collect();
        let rows: Vec<(Vec<Datum>, f32)> = match filter {
            None if vc.hnsw.is_some() => {
                let mut out = Vec::new();
                for h in txn.vector_search_ann(schema, col, query, k, ef)? {
                    if let Some(r) = txn.get_row(schema, &h.pk)? {
                        out.push((r, h.distance));
                    }
                }
                out
            }
            None => {
                let mut out = Vec::new();
                for h in txn.vector_search(schema, col, query, k)? {
                    if let Some(r) = txn.get_row(schema, &h.pk)? {
                        out.push((r, h.distance));
                    }
                }
                out
            }
            Some(f) => {
                let plan = self.plan_filter(txn, schema, f)?;
                let opts = HybridOptions {
                    ef,
                    // Index na ho to exact (matching rows par), warna Auto.
                    strategy: if vc.hnsw.is_some() {
                        HybridStrategy::Auto
                    } else {
                        HybridStrategy::PreFilter
                    },
                    ..HybridOptions::default()
                };
                txn.hybrid_search(schema, col, query, k, &plan, &opts)?
                    .hits
                    .into_iter()
                    .map(|h| (h.row, h.distance))
                    .collect()
            }
        };
        Ok(QueryResult::Scored { cols, rows })
    }

    // Expr -> model ka `Filter`: ek indexed `==` seedha index se, baaki sab ke liye matching pks scan se.
    fn plan_filter(&self, txn: &ModelTxn, schema: &TableSchema, f: &Expr) -> Result<Filter> {
        if let Expr::Cmp {
            col,
            op: wisedb_lang::CmpOp::Eq,
            value,
        } = f
        {
            if let Some(ix) = schema
                .indexes
                .iter()
                .find(|ix| &schema.columns[ix.col].name == col)
            {
                return Ok(Filter::IndexEq {
                    index: ix.name.clone(),
                    value: coerce(&schema.columns[ix.col], value.clone())?,
                });
            }
        }
        let rows = self.select(txn, schema, Some(f), None)?;
        Ok(Filter::PkIn(
            rows.iter().map(|r| pick(r, &schema.primary_key)).collect(),
        ))
    }
}

// Nateeje mein rows `max` se zyada ho to `TooManyRows` (chupchap kaatna nahi: client ko adhura nateeja sahi na lage).
fn check_rows(out: &QueryResult, max: Option<usize>) -> Result<()> {
    let n = match out {
        QueryResult::Rows { rows, .. } => rows.len(),
        QueryResult::Scored { rows, .. } => rows.len(),
        QueryResult::Ok | QueryResult::Affected(_) | QueryResult::Value(_) => return Ok(()),
    };
    match max {
        Some(m) if n > m => Err(ExecError::TooManyRows(n, m)),
        _ => Ok(()),
    }
}

// Result ke column naam.
fn out_columns(schema: &TableSchema) -> Vec<String> {
    match schema.model {
        DataModel::Document => vec!["id".into(), "doc".into()],
        _ => schema.columns.iter().map(|c| c.name.clone()).collect(),
    }
}

fn pick(row: &[Datum], idx: &[usize]) -> Vec<Datum> {
    idx.iter().map(|&i| row[i].clone()).collect()
}

// Naamon ko column indices mein; anjaan ya dohra naam error.
fn column_indices(schema: &TableSchema, names: &[String]) -> Result<Vec<usize>> {
    let mut out: Vec<usize> = Vec::new();
    for n in names {
        let i = schema
            .columns
            .iter()
            .position(|c| &c.name == n)
            .ok_or_else(|| ExecError::NoSuchColumn {
                table: schema.name.clone(),
                column: n.clone(),
            })?;
        if out.contains(&i) {
            return Err(ExecError::BadValue(format!("column `{n}` do baar")));
        }
        out.push(i);
    }
    Ok(out)
}

// Row se column ki value. Document mein anjaan field = `None` (match nahi), baaki mein pehle hi validate ho chuka.
fn row_get(schema: &TableSchema, row: &[Datum], col: &str) -> Result<Option<Datum>> {
    if schema.model == DataModel::Document {
        return Ok(match (col, &row[1]) {
            ("id", _) => Some(row[0].clone()),
            ("doc", d) => Some(d.clone()),
            (c, Datum::Json(Value::Object(m))) => m.get(c).map(json_to_datum),
            _ => None,
        });
    }
    Ok(schema
        .columns
        .iter()
        .position(|c| c.name == col)
        .map(|i| row[i].clone()))
}

// Value ko column ke type mein: Int->Float, Text->Json/Bytes. Baaki jaisa hai (model `check_row` pakdega).
fn coerce(col: &ColumnDef, v: Datum) -> Result<Datum> {
    Ok(match (col.ty, v) {
        (ColType::Float, Datum::Int(i)) => Datum::Float(i as f64),
        (ColType::Json, Datum::Text(s)) => Datum::Json(
            serde_json::from_str(&s)
                .map_err(|e| ExecError::BadValue(format!("`{}`: JSON nahi: {e}", col.name)))?,
        ),
        (ColType::Bytes, Datum::Text(s)) => Datum::Bytes(s.into_bytes()),
        (_, Datum::Null) => Datum::Null,
        (ty, v) if ty.accepts(&v) => v,
        (_, v) => {
            return Err(ExecError::BadValue(format!(
                "`{}` ke liye {} nahi chalega",
                col.name,
                v.type_name()
            )))
        }
    })
}

// Projection lagao.
fn project(
    schema: &TableSchema,
    names: &[String],
    rows: Vec<Vec<Datum>>,
    p: &Projection,
) -> Result<(Vec<String>, Vec<Vec<Datum>>)> {
    match p {
        Projection::All => Ok((names.to_vec(), rows)),
        Projection::Columns(cols) => {
            // Document mein "id"/"doc" ke alawa top-level JSON field bhi maange ja sakte hain.
            let doc = schema.model == DataModel::Document;
            let mut out = Vec::with_capacity(rows.len());
            for row in &rows {
                let mut r = Vec::with_capacity(cols.len());
                for c in cols {
                    match names.iter().position(|n| n == c) {
                        Some(i) => r.push(row[i].clone()),
                        None if doc => r.push(row_get(schema, row, c)?.unwrap_or(Datum::Null)),
                        None => {
                            return Err(ExecError::NoSuchColumn {
                                table: schema.name.clone(),
                                column: c.clone(),
                            })
                        }
                    }
                }
                out.push(r);
            }
            Ok((cols.clone(), out))
        }
    }
}
