//! Prepared statements (Day 37): ek baar lex + command pehchano, phir values **bind** karo.
//!
//! Values kabhi text mein nahi jodi jaati aur kabhi lex nahi hoti: parser param marker ki jagah seedha [`wisedb_model::Datum`] uthata
//! hai, isliye value ke andar kuch bhi likha ho (quote, statement ka ant, command ke words) wo sirf data rehta hai.
//!
//! Schema yahan cache nahi hota (sirf tokens aur command): planning har execute par hoti hai, isliye DDL ke baad bhi
//! purana prepared statement naye schema par chalta hai.

use std::collections::HashMap;
use std::sync::Arc;

use crate::lexer::Spanned;

// Ek statement: tokens, kaun sa command jeeta, aur is se pehle kitne params the.
#[derive(Clone, Debug)]
pub(crate) struct PreparedStmt {
    pub(crate) toks: Vec<Spanned>,
    pub(crate) cmd: usize,
    pub(crate) first_param: usize,
}

/// Tayyar script (`Language::prepare`). `Language::bind` se `Op` banta hai.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub(crate) stmts: Vec<PreparedStmt>,
    pub(crate) params: usize,
    pub(crate) end_pos: (usize, usize),
}

impl Prepared {
    /// Kitni values deni hongi (poori script ke markers, bayein se dayein).
    pub fn param_count(&self) -> usize {
        self.params
    }

    /// Kitne statements hain.
    pub fn statement_count(&self) -> usize {
        self.stmts.len()
    }
}

/// Ek session ke prepared statements: id -> statement, sabse purana use hua pehle hatta hai (LRU).
#[derive(Debug, Default)]
pub struct PreparedCache {
    map: HashMap<u64, (Arc<Prepared>, u64)>, // id -> (statement, aakhri use ka tick)
    next_id: u64,
    tick: u64,
}

impl PreparedCache {
    /// Rakho aur id lo (1 se shuru, kabhi dohraati nahi). `max` se zyada ho to sabse purana hatao (`max` 0 = 1).
    pub fn insert(&mut self, prepared: Prepared, max: usize) -> u64 {
        while self.map.len() >= max.max(1) {
            let oldest = self
                .map
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(id, _)| *id);
            let Some(oldest) = oldest else { break };
            self.map.remove(&oldest);
        }
        self.next_id += 1;
        self.tick += 1;
        self.map
            .insert(self.next_id, (Arc::new(prepared), self.tick));
        self.next_id
    }

    /// Statement lo (`None` = kabhi nahi bana ya hat gaya).
    pub fn get(&mut self, id: u64) -> Option<Arc<Prepared>> {
        self.tick += 1;
        let tick = self.tick;
        let (p, used) = self.map.get_mut(&id)?;
        *used = tick;
        Some(Arc::clone(p))
    }

    /// Kitne rakhe hain.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Koi nahi?
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}
