//! WriteBatch: kai writes ko ek saath, ek unit ki tarah likhne ke liye.

use bytes::Bytes;

/// Batch ke andar ka ek operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchOp {
    /// `key` ko `value` par set karo.
    Put {
        /// Jis key par likhna hai.
        key: Bytes,
        /// Jo value likhni hai.
        value: Bytes,
    },
    /// `key` ko delete karo (tombstone likhna).
    Delete {
        /// Jis key ko delete karna hai.
        key: Bytes,
    },
}

/// Operations ki ek ordered list jo ek saath apply hoti hai.
///
/// WAL mein poora batch ek hi record banta hai, isliye crash ke baad ya to
/// batch ke saare operations dikhte hain, ya ek bhi nahi (atomic).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteBatch {
    // Operations usi order mein jisme add kiye gaye; order zaroori hai (aakhri op jeetta hai).
    ops: Vec<BatchOp>,
}

impl WriteBatch {
    /// Naya khaali batch.
    pub fn new() -> Self {
        // Default mein ops khaali Vec hota hai.
        Self::default()
    }

    /// Batch mein ek Put jodta hai.
    pub fn put(&mut self, key: Bytes, value: Bytes) {
        // `&mut self` chahiye kyunki hum apni list badal rahe hain.
        self.ops.push(BatchOp::Put { key, value });
    }

    /// Batch mein ek Delete jodta hai.
    pub fn delete(&mut self, key: Bytes) {
        self.ops.push(BatchOp::Delete { key });
    }

    /// Batch mein operations ki ginti.
    pub fn len(&self) -> usize {
        self.ops.len()
    }

    /// `true` agar batch mein koi operation nahi hai.
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// Operations ko insert hone ke order mein dikhata hai.
    pub fn iter(&self) -> std::slice::Iter<'_, BatchOp> {
        // Slice ka iterator seedha de dete hain, koi copy nahi.
        self.ops.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // &str se Bytes banane ka helper.
    fn b(s: &str) -> Bytes {
        Bytes::copy_from_slice(s.as_bytes())
    }

    // Naya batch khaali hona chahiye.
    #[test]
    fn new_batch_is_empty() {
        let batch = WriteBatch::new();
        assert!(batch.is_empty());
        assert_eq!(batch.len(), 0);
        assert_eq!(batch.iter().count(), 0);
    }

    // Operations usi order mein milne chahiye jisme daale gaye.
    #[test]
    fn ops_keep_insertion_order() {
        let mut batch = WriteBatch::new();
        batch.put(b("a"), b("1"));
        batch.delete(b("b"));
        batch.put(b("a"), b("2"));
        assert_eq!(batch.len(), 3);
        assert!(!batch.is_empty());
        let ops: Vec<&BatchOp> = batch.iter().collect();
        assert_eq!(
            ops,
            vec![
                &BatchOp::Put {
                    key: b("a"),
                    value: b("1")
                },
                &BatchOp::Delete { key: b("b") },
                &BatchOp::Put {
                    key: b("a"),
                    value: b("2")
                },
            ]
        );
    }

    // Clone ke baad dono batch barabar hone chahiye.
    #[test]
    fn clone_is_equal() {
        let mut batch = WriteBatch::new();
        batch.put(b("k"), b("v"));
        assert_eq!(batch.clone(), batch);
    }
}
