//! Cost model (Day 56): stats se andaaza ki filter kitni rows dega aur har rasta kitna mehnga hai.
//!
//! Cost = padhe jaane wale blocks + process hone wali rows (dono ek hi paimane par). Ye sirf plan **chunne** ke liye hai:
//! har plan ka nateeja wahi hota hai, kyunki poora filter rows par dobara lagta hai.

use wisedb_lang::{CmpOp, Expr};
use wisedb_model::{DataModel, Datum, KeyRange, Probe, TableSchema, TableStats};

use crate::plan::{column_bounds, conjuncts, inverted_probe, Plan};

// Ek block (bytes); ek block padhne ki cost 1.
const BLOCK: f64 = 4096.0;
// Ek row dekhne / filter karne ki CPU cost.
const ROW_CPU: f64 = 0.01;
// Index se mili ek row ka alag point lookup (scan ki agli row se bahut mehnga).
const RANDOM_ROW: f64 = 0.1;
// Ek index entry padhna.
const ENTRY: f64 = 0.005;
// Ek scan kholna.
const SEEK: f64 = 0.05;
// Jis column ke stats nahi: `==` aur range ka andaaza.
pub(crate) const DEFAULT_EQ: f64 = 0.1;
const DEFAULT_RANGE: f64 = 0.33;

// Column `col` par `== value` wali rows ka hissa.
pub(crate) fn eq_fraction(stats: &TableStats, col: usize, value: &Datum) -> f64 {
    stats
        .columns
        .get(&col)
        .map_or(DEFAULT_EQ, |c| c.eq_fraction(value, stats.rows))
}

// Column `col` par range wali rows ka hissa.
fn range_fraction(stats: &TableStats, col: usize, lo: Option<&Datum>, hi: Option<&Datum>) -> f64 {
    stats
        .columns
        .get(&col)
        .map_or(DEFAULT_RANGE, |c| c.range_fraction(lo, hi, stats.rows))
}

// Probe se (matching rows, padhi jaane wali index entries).
fn probe_rows(stats: &TableStats, probe: &Probe) -> (f64, f64) {
    let n = stats.rows as f64;
    match probe {
        Probe::Term(prefix) => {
            // prefix = kind byte, phir index id (4 bytes)
            let id = prefix
                .get(1..5)
                .and_then(|b| b.try_into().ok())
                .map(u32::from_be_bytes);
            let m = id
                .and_then(|id| stats.inverted.get(&id))
                .map_or(n * DEFAULT_EQ, |t| t.matches(prefix))
                .min(n);
            (m, m)
        }
        Probe::And(parts) => {
            let (mut rows, mut entries) = (n, 0.0);
            for p in parts {
                let (m, e) = probe_rows(stats, p);
                // shartein aapas mein azaad maan lo
                rows *= m / n.max(1.0);
                entries += e;
            }
            (rows, entries)
        }
        Probe::Or(parts) => {
            let (mut rows, mut entries) = (0.0, 0.0);
            for p in parts {
                let (m, e) = probe_rows(stats, p);
                rows += m;
                entries += e;
            }
            (rows.min(n), entries)
        }
    }
}

// Ek expression (jo column seemaon mein nahi gini gayi) kitna hissa rakhti hai.
fn fraction(schema: &TableSchema, stats: &TableStats, expr: &Expr) -> f64 {
    match expr {
        Expr::And(a, b) => fraction(schema, stats, a) * fraction(schema, stats, b),
        Expr::Or(a, b) => {
            let (a, b) = (fraction(schema, stats, a), fraction(schema, stats, b));
            a + b - a * b
        }
        Expr::Not(a) => 1.0 - fraction(schema, stats, a),
        Expr::Exists { .. } => 1.0 - DEFAULT_EQ,
        leaf => {
            // inverted index ke term stats ho to unse
            if let Some(probe) = inverted_probe(schema, leaf) {
                return probe_rows(stats, &probe).0 / (stats.rows.max(1) as f64);
            }
            match leaf {
                Expr::Cmp {
                    col,
                    op: CmpOp::Eq,
                    value,
                } => schema
                    .columns
                    .iter()
                    .position(|c| &c.name == col)
                    .map_or(DEFAULT_EQ, |i| eq_fraction(stats, i, value)),
                Expr::PathCmp { op: CmpOp::Eq, .. } | Expr::Contains { .. } => DEFAULT_EQ,
                _ => DEFAULT_RANGE,
            }
        }
    }
}

/// Filter se kitni rows bachengi (andaaza).
pub(crate) fn estimate_rows(
    schema: &TableSchema,
    stats: &TableStats,
    filter: Option<&Expr>,
) -> f64 {
    let Some(filter) = filter else {
        return stats.rows as f64;
    };
    let mut out = stats.rows as f64;
    // Relational: top-level `col op value` shartein column ke hisaab se jodo (between = ek range, do alag nahi).
    let mut conj = Vec::new();
    if schema.model == DataModel::Relational {
        conjuncts(filter, &mut conj);
    }
    for (i, col) in schema.columns.iter().enumerate() {
        let b = column_bounds(col, &conj);
        if let Some(v) = &b.eq {
            out *= eq_fraction(stats, i, v);
        } else if b.lower.is_some() || b.upper.is_some() {
            let lo = b.lower.as_ref().map(|b| &b.value);
            let hi = b.upper.as_ref().map(|b| &b.value);
            out *= range_fraction(stats, i, lo, hi);
        }
    }
    // baaki (or / not / path / contains) alag se
    let mut stack = vec![filter];
    while let Some(e) = stack.pop() {
        match e {
            Expr::And(a, b) => stack.extend([a.as_ref(), b.as_ref()]),
            // upar gin liya
            Expr::Cmp { .. } if schema.model == DataModel::Relational => {}
            other => out *= fraction(schema, stats, other),
        }
    }
    out
}

// Key range se kitni entries / rows padhni padengi. `cols` = key ke columns.
fn key_rows(stats: &TableStats, cols: &[usize], range: &KeyRange) -> f64 {
    let mut out = stats.rows as f64;
    for (v, &c) in range.eq.iter().zip(cols) {
        out *= eq_fraction(stats, c, v);
    }
    let lo = range.lower.as_ref().map(|b| &b.value);
    // `col < x` mein planner ne neeche `> Null` joda hota hai: wo asli seema nahi
    let lo = lo.filter(|v| **v != Datum::Null);
    let hi = range.upper.as_ref().map(|b| &b.value);
    if let Some(&c) = cols
        .get(range.eq.len())
        .filter(|_| lo.is_some() || hi.is_some())
    {
        out *= range_fraction(stats, c, lo, hi);
    }
    out
}

/// Ek plan ki cost. `out` = filter ke baad ki andaazan rows; `sorted` = source ORDER BY ke order mein deta hai;
/// `ordered` = ORDER BY hai.
pub(crate) fn cost(
    schema: &TableSchema,
    stats: &TableStats,
    plan: &Plan,
    (out, sorted, ordered, limit): (f64, bool, bool, Option<usize>),
) -> f64 {
    let n = stats.rows as f64;
    let row_blocks = stats.avg_row_bytes / BLOCK;
    let scan = |rows: f64| rows * (row_blocks + ROW_CPU);
    let lookup = |rows: f64| rows * (RANDOM_ROW + row_blocks + ROW_CPU);
    let (fixed, variable) = match plan {
        Plan::PkRange(range) => (SEEK, scan(key_rows(stats, &schema.primary_key, range))),
        Plan::Index { index, range } => {
            let m = schema
                .indexes
                .iter()
                .find(|ix| &ix.name == index)
                .map_or(n, |ix| key_rows(stats, &ix.columns(), range));
            (SEEK, m * ENTRY + lookup(m))
        }
        Plan::Inverted(probe) => {
            let (rows, entries) = probe_rows(stats, probe);
            (SEEK, entries * ENTRY + lookup(rows))
        }
        _ => (0.0, scan(n)),
    };
    // order pehle se ho to `limit` poori hote hi scan ruk jaata hai
    let part = match limit {
        Some(l) if sorted && out > l as f64 => l as f64 / out,
        _ => 1.0,
    };
    let sort = if ordered && !sorted {
        out * (out + 2.0).log2() * ROW_CPU * 0.5
    } else {
        0.0
    };
    fixed + variable * part + sort
}

/// `plan` se matching rows nikaalne ka kharch, poori table ke scan ke hisse mein (1 = utna hi). `share` = matching hissa.
pub(crate) fn scan_share(schema: &TableSchema, stats: &TableStats, plan: &Plan, share: f64) -> f64 {
    let shape = (stats.rows as f64 * share, false, false, None);
    if plan.is_point() {
        return 1.0 / stats.rows.max(1) as f64;
    }
    cost(schema, stats, plan, shape) / cost(schema, stats, &Plan::Full, shape)
}
