//! Streaming aur cursors: bade `Fetch` ka nateeja poora RAM mein banane ki jagah chunks mein.
//!
//! - **`Executor::execute_stream`**: `Fetch` ki rows lazy pipeline se nikalti hain aur `sink` ko chunk-chunk (max `chunk_rows`
//!   rows YA max `chunk_bytes` bytes) milti hain. `sink` ke `false` lautane par (client chala gaya) scan wahin ruk jaata hai
//!   aur transaction drop. Baaki statements ka nateeja ek hi chunk mein aata hai.
//! - **`Cursor`**: ek khula, snapshot par tika scan. `open_cursor` snapshot (`read_ts`) pakadta hai, `fetch_more` agle `n`
//!   rows deta hai (pichhli row ki raw key ke baad se scan dobara kholkar: iterator transaction ko udhaar leta hai, isliye
//!   usse cursor mein rakh nahi sakte). Cursor transaction ki tarah GC watermark rokta hai, isliye server use TTL se hatata hai.

use std::time::Instant;

use wisedb_lang::{Expr, Op, OrderKey, Projection};
use wisedb_model::{Datum, ModelTxn, TableSchema};
use wisedb_storage::WorkMem;

use crate::error::{ExecError, Result};
use crate::executor::{out_columns, project, projected, Executor, Need};
use crate::plan::Plan;
use crate::session::{QueryResult, Session};

/// Chunk ki seemayein.
#[derive(Clone, Copy, Debug)]
pub struct StreamOpts {
    /// Ek chunk mein adhiktam rows.
    pub chunk_rows: usize,
    /// Ek chunk ka lagbhag adhiktam size (bytes). Row isse badi ho to akeli ek chunk mein jaati hai.
    pub chunk_bytes: usize,
}

impl Default for StreamOpts {
    fn default() -> Self {
        Self {
            chunk_rows: 1000,
            chunk_bytes: 1 << 20,
        }
    }
}

/// Stream ka ek tukda.
#[derive(Clone, Debug, PartialEq)]
pub enum Chunk {
    /// `Fetch` ki rows. `cols` sirf statement ke pehle chunk mein (`Some`). `last` = is statement ki rows khatam.
    Rows {
        /// Column naam (pehle chunk mein).
        cols: Option<Vec<String>>,
        /// Rows.
        rows: Vec<Vec<Datum>>,
        /// Statement ka aakhri chunk?
        last: bool,
    },
    /// Rows ke alawa kisi statement ka poora nateeja (ek hi chunk).
    Other(QueryResult),
}

/// Khula cursor (dekho module docs). Executor ke `fetch_more` se chalta hai.
#[derive(Debug)]
pub struct Cursor {
    // Snapshot transaction: cursor ke jeete jee `read_ts` ka data stable aur GC watermark ruka rehta hai.
    txn: ModelTxn,
    schema: TableSchema,
    names: Vec<String>,
    projection: Projection,
    filter: Option<Expr>,
    plan: Plan,
    // Pichhli row ki raw key (`None` = abhi kuch nahi padha).
    resume: Option<Vec<u8>>,
    // `limit` mein se bachi rows (`None` = koi limit nahi).
    remaining: Option<usize>,
    // Ek page (`fetch_more`) ke buffer ki seema (khulte waqt session se).
    work_mem: Option<usize>,
    done: bool,
    /// Kab khola gaya.
    pub created: Instant,
    /// Aakhri `fetch_more` (ya open) kab hua.
    pub last_used: Instant,
}

impl Cursor {
    /// Output columns (projection ke baad).
    pub fn columns(&self) -> Vec<String> {
        match &self.projection {
            Projection::All => self.names.clone(),
            Projection::Columns(c) => c.clone(),
            Projection::Paths(p) => p.iter().map(|c| c.name.clone()).collect(),
        }
    }

    /// Saari rows de di gayi?
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Cursor ka snapshot ts (kaun sa data dikhta hai).
    pub fn read_ts(&self) -> u64 {
        self.txn.read_ts().0
    }
}

// Row ke bytes ka andaza (chunk ka size tay karne ke liye; sahi serialization size nahi).
fn row_bytes(row: &[Datum]) -> usize {
    row.iter()
        .map(|d| {
            8 + match d {
                Datum::Text(s) => s.len(),
                Datum::Bytes(b) => b.len(),
                Datum::Json(j) => j.to_string().len(),
                Datum::Vector(v) => v.len() * 4,
                _ => 0,
            }
        })
        .sum()
}

impl Executor {
    /// `op` chalao aur nateeja chunks mein `sink` ko do. `sink` `false` lautaye (receiver band) to rukkar `Ok(())`.
    ///
    /// - `Fetch`: lazy pipeline; session ki khuli txn ho to uske snapshot par, warna naya read-only snapshot jo ant mein
    ///   (ya `sink` ke `false` par) chhod diya jaata hai. `session.limits.deadline` scan par lagta hai; `max_rows` yahan
    ///   NAHI lagta (streaming ka matlab hi bade nateeje hain: memory chunk se bandhi hai).
    /// - Baaki ops: `execute` jaisa, ek `Chunk::Other`.
    pub fn execute_stream(
        &self,
        session: &mut Session,
        op: Op,
        opts: StreamOpts,
        sink: &mut dyn FnMut(Chunk) -> bool,
    ) -> Result<()> {
        if matches!(op, Op::Aggregate(_)) {
            return self.stream_aggregate(session, op, opts, sink);
        }
        let Op::Fetch {
            table,
            cols,
            filter,
            limit,
            order,
        } = op
        else {
            let r = self.execute(session, op)?;
            sink(Chunk::Other(r));
            return Ok(());
        };
        let deadline = session.limits.deadline;
        // ORDER BY index se na mile to sort buffer isi seema mein.
        let mut work = self.work_mem(session.limits.work_mem);
        if let Some(txn) = session.txn.as_mut() {
            txn.set_deadline(deadline);
            let query = (filter.as_ref(), order.as_slice(), limit);
            return self.stream_fetch(txn, &table, &cols, query, &mut work, opts, sink);
        }
        let mut txn = self.db().begin();
        txn.set_deadline(deadline);
        let query = (filter.as_ref(), order.as_slice(), limit);
        let out = self.stream_fetch(&txn, &table, &cols, query, &mut work, opts, sink);
        // Read-only snapshot: kuch likha nahi, bas chhod do (watermark aage badhe).
        txn.rollback();
        out
    }

    // Day 57: aggregate ka nateeja pehle banta hai (memory `work_mem` se bandhi), phir chunks mein jaata hai.
    // `Fetch` streaming ki tarah `max_rows` nahi lagta.
    fn stream_aggregate(
        &self,
        session: &mut Session,
        op: Op,
        opts: StreamOpts,
        sink: &mut dyn FnMut(Chunk) -> bool,
    ) -> Result<()> {
        let max_rows = session.limits.max_rows.take();
        let out = self.execute(session, op);
        session.limits.max_rows = max_rows;
        let QueryResult::Rows { cols, rows } = out? else {
            return Err(ExecError::Unsupported("aggregate ne rows nahi di".into()));
        };
        let mut rows = rows.into_iter().peekable();
        let mut cols = Some(cols);
        loop {
            let (mut batch, mut bytes) = (Vec::new(), 0usize);
            while batch.len() < opts.chunk_rows.max(1) && bytes < opts.chunk_bytes.max(1) {
                let Some(row) = rows.next() else { break };
                bytes += row_bytes(&row);
                batch.push(row);
            }
            let last = rows.peek().is_none();
            let chunk = Chunk::Rows {
                cols: cols.take(),
                rows: batch,
                last,
            };
            // receiver gaya ya sab bhej diya
            if !sink(chunk) || last {
                return Ok(());
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn stream_fetch(
        &self,
        txn: &ModelTxn,
        table: &str,
        cols: &Projection,
        // (filter, order by, limit)
        (filter, order, limit): (Option<&Expr>, &[OrderKey], Option<usize>),
        work: &mut WorkMem,
        opts: StreamOpts,
        sink: &mut dyn FnMut(Chunk) -> bool,
    ) -> Result<()> {
        let schema = self.table_of(txn, table)?;
        let names = out_columns(&schema);
        let plan = self.plan_select(&schema, filter, order, limit)?;
        // Projection ki galti (anjaana column) pehli row se pehle pakdo: khaali `project` columns validate nahi karta,
        // isliye ek khaali batch par bhi chalate hain jo naam check karta hai (rows na ho to naam hi dekhta hai).
        let (out_cols, _) = project(&schema, &names, Vec::new(), cols)?;
        validate_projection(&schema, &names, cols)?;
        let used = projected(cols);
        let need = used.as_deref().map_or(Need::default(), Need::columns);
        let source = self.pipeline(txn, &schema, &plan, filter, None, limit, need, work)?;
        // Limit iterator par `take`: poora hote hi source aage nahi padha jaata.
        let source: Box<dyn Iterator<Item = _>> = match limit {
            Some(l) => Box::new(source.take(l)),
            None => source,
        };
        let mut batch: Vec<Vec<Datum>> = Vec::new();
        let mut bytes = 0usize;
        let mut first = true;
        // `peekable`: chunk bharte hi dekh sakein ki source khatam hai, taaki exact multiple par bhi alag khaali "last"
        // chunk na jaaye (aakhri bhara chunk hi `last` ho).
        let mut source = source.peekable();
        while let Some(item) = source.next() {
            let (_, row) = item?;
            bytes += row_bytes(&row);
            batch.push(row);
            if batch.len() >= opts.chunk_rows.max(1) || bytes >= opts.chunk_bytes.max(1) {
                if source.peek().is_none() {
                    break; // ye hi aakhri chunk hai: neeche `last: true` ke saath jayega
                }
                let rows = project(&schema, &names, std::mem::take(&mut batch), cols)?.1;
                bytes = 0;
                let c = Chunk::Rows {
                    cols: first.then(|| out_cols.clone()),
                    rows,
                    last: false,
                };
                first = false;
                if !sink(c) {
                    return Ok(()); // receiver gaya: scan yahin band
                }
            }
        }
        let rows = project(&schema, &names, batch, cols)?.1;
        sink(Chunk::Rows {
            cols: first.then(|| out_cols.clone()),
            rows,
            last: true,
        });
        Ok(())
    }

    /// Cursor kholo: `op` ek `Fetch` hona chahiye aur session mein khuli transaction nahi (cursor ka apna snapshot hota
    /// hai). Snapshot abhi pakda jaata hai; rows `fetch_more` se aati hain.
    pub fn open_cursor(&self, session: &Session, op: Op) -> Result<Cursor> {
        let Op::Fetch {
            table,
            cols,
            filter,
            limit,
            order,
        } = op
        else {
            return Err(ExecError::Unsupported(
                "cursor sirf ek fetch statement par khulta hai".into(),
            ));
        };
        if session.in_transaction() {
            return Err(ExecError::Unsupported(
                "cursor khuli transaction ke andar nahi khulta (uska apna snapshot hota hai)"
                    .into(),
            ));
        }
        let txn = self.db().begin();
        let schema = self.table_of(&txn, &table)?;
        let names = out_columns(&schema);
        let plan = self.plan_select(&schema, filter.as_ref(), &order, limit)?;
        project(&schema, &names, Vec::new(), &cols)?;
        validate_projection(&schema, &names, &cols)?;
        let now = Instant::now();
        Ok(Cursor {
            txn,
            schema,
            names,
            projection: cols,
            filter,
            plan,
            resume: None,
            remaining: limit,
            work_mem: session.limits.work_mem,
            done: limit == Some(0),
            created: now,
            last_used: now,
        })
    }

    /// Cursor se agle `n` tak rows. `done` = ab aur rows nahi (cursor band kar sakte ho).
    pub fn fetch_more(&self, c: &mut Cursor, n: usize) -> Result<(Vec<Vec<Datum>>, bool)> {
        c.last_used = Instant::now();
        if c.done || n == 0 {
            return Ok((Vec::new(), c.done));
        }
        let want = c.remaining.map_or(n, |r| r.min(n));
        let mut rows = Vec::with_capacity(want.min(1024));
        let mut last_key = None;
        // Page poora RAM mein banta hai: isliye `work_mem` lagta hai. Fail par cursor aage nahi badhta, chhota page maango.
        let mut work = self.work_mem(c.work_mem);
        // Iterator `c` ko udhaar leta hai: scope ke andar collect, baahar aakar `c` badlo.
        {
            let used = projected(&c.projection);
            let need = Need {
                key: true,
                ..used.as_deref().map_or(Need::default(), Need::columns)
            };
            let it = self.pipeline(
                &c.txn,
                &c.schema,
                &c.plan,
                c.filter.as_ref(),
                c.resume.as_deref(),
                Some(want),
                need,
                &mut work,
            )?;
            // sort wala plan page ki rows pehle hi gin chuka hai
            let presorted = matches!(c.plan, Plan::Sorted { .. });
            for item in it.take(want) {
                let (key, row) = item?;
                if !presorted {
                    work.charge(Datum::row_mem_bytes(&row))?;
                }
                last_key = Some(key);
                rows.push(row);
            }
        }
        let got = rows.len();
        if let Some(k) = last_key {
            c.resume = Some(k);
        }
        if let Some(r) = c.remaining.as_mut() {
            *r -= got;
            if *r == 0 {
                c.done = true;
            }
        }
        // `want` se kam mili = source khatam.
        if got < want {
            c.done = true;
        }
        let rows = project(&c.schema, &c.names, rows, &c.projection)?.1;
        Ok((rows, c.done))
    }
}

// `project` khaali rows par columns jaanchta nahi (rows par loop hota hai), to naam yahan jaanch lo.
fn validate_projection(schema: &TableSchema, names: &[String], p: &Projection) -> Result<()> {
    if let Projection::Columns(cols) = p {
        let doc = schema.model == wisedb_model::DataModel::Document;
        for c in cols {
            if !names.contains(c) && !doc {
                return Err(ExecError::NoSuchColumn {
                    table: schema.name.clone(),
                    column: c.clone(),
                });
            }
        }
    }
    Ok(())
}
