//! MergeIterator: kai sorted sources (MemTable, SSTables) ko ek sorted stream mein lazily milata hai.
//!
//! # Kaise kaam karta hai
//! Har source ek sorted iterator hai. Ek min-heap mein har source ki **agli** entry rakhte hain. Sabse chhoti
//! key nikaalte hain; us source ki agli entry heap mein daalte hain. Isse ek waqt par har source ki sirf ek
//! entry memory mein hoti hai, aur jitna padhna ho utna hi disk padhta hai (`take(10)` poori file nahi padhta).
//!
//! # Same key kai sources mein ho to
//! Sources **nayi se purani** ke order mein diye jaate hain (pehli source sabse nayi). Same key par sabse nayi
//! source jeet-ti hai, baaki ki entries chupchaap hata di jaati hain. Yahi LSM ka "nayi value purani ko dabati hai"
//! niyam hai. Tombstone (`Entry::Delete`) bhi yahan se **guzarta hai**: use hatana (scan) ya rakhna (compaction)
//! caller ka kaam hai.
//!
//! # Error
//! Source se error aaye to turant wahi `Err` milta hai aur iterator band ho jaata hai. Aage badhna galat hota:
//! jis source ne error diya uski nayi entry shayad bachi hui purani values ko dabati, to baad ka data galat ho sakta.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;

use bytes::Bytes;

use crate::error::Result;
use crate::memtable::Entry;

/// Ek sorted source ka item: `(key, entry)` ya error.
pub type EntryResult = Result<(Bytes, Entry)>;

/// Heap mein rakhi ek source ki agli entry.
struct HeapItem {
    // Entry ki key (heap ka mukhya order yahi hai).
    key: Bytes,
    // Source ka number: chhota = nayi source. Same key par chhota rank pehle nikalta hai, yaani nayi jeetti hai.
    rank: usize,
    // Entry (Put ya tombstone).
    entry: Entry,
}

// Order sirf (key, rank) se tay hota hai. `rank` har source ka alag hai, isliye ye kabhi barabar nahi hote.
impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.rank == other.rank
    }
}
impl Eq for HeapItem {}
impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key
            .cmp(&other.key)
            .then_with(|| self.rank.cmp(&other.rank))
    }
}

/// Kai sorted sources ka lazy k-way merge.
pub struct MergeIterator<'a> {
    // Sources, nayi se purani. Index hi unka `rank` hai.
    sources: Vec<Box<dyn Iterator<Item = EntryResult> + 'a>>,
    // Min-heap (std ka BinaryHeap max-heap hai, isliye `Reverse`).
    heap: BinaryHeap<Reverse<HeapItem>>,
    // Pehli entries heap mein bhari ja chuki hain?
    started: bool,
    // Sirf yahi source bachi hai (baaki khatam): iski entries seedhe, bina heap ke.
    last: Option<usize>,
    // Khatam ya error ke baad band.
    done: bool,
}

impl<'a> MergeIterator<'a> {
    /// `sources` **nayi se purani** order mein hone chahiye, aur har source ki keys strictly badhti hui.
    pub fn new(sources: Vec<Box<dyn Iterator<Item = EntryResult> + 'a>>) -> Self {
        Self {
            heap: BinaryHeap::with_capacity(sources.len()),
            sources,
            started: false,
            last: None,
            done: false,
        }
    }

    // `rank` wali source ki agli entry heap mein daalo. Source khatam ho to kuch nahi.
    fn refill(&mut self, rank: usize) -> Result<()> {
        if let Some(item) = self.sources[rank].next() {
            let (key, entry) = item?;
            self.heap.push(Reverse(HeapItem { key, rank, entry }));
        }
        Ok(())
    }

    // `next` ka asli kaam. Err par caller `done` set karta hai.
    fn advance(&mut self) -> Result<Option<(Bytes, Entry)>> {
        // Pehli baar: har source ki pehli entry.
        if !self.started {
            self.started = true;
            for rank in 0..self.sources.len() {
                self.refill(rank)?;
            }
        }
        if let Some(rank) = self.last {
            return self.sources[rank].next().transpose();
        }
        // Sabse chhoti key (aur usme sabse nayi source).
        let Some(Reverse(top)) = self.heap.pop() else {
            return Ok(None);
        };
        // Heap khaali = baaki saari sources khatam: ab na kisi se tulna hai, na koi purani entry dabani.
        if self.heap.is_empty() {
            self.last = Some(top.rank);
            return Ok(Some((top.key, top.entry)));
        }
        self.refill(top.rank)?;
        // Same key wali baaki (purani) sources ki entries hata do aur unki agli entries bharo.
        while let Some(Reverse(next)) = self.heap.peek() {
            if next.key != top.key {
                break;
            }
            let Some(Reverse(shadowed)) = self.heap.pop() else {
                break;
            };
            self.refill(shadowed.rank)?;
        }
        Ok(Some((top.key, top.entry)))
    }
}

impl Iterator for MergeIterator<'_> {
    type Item = EntryResult;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.advance() {
            Ok(Some(item)) => Some(Ok(item)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::StorageError;
    use crate::sstable::{SsTableBuilder, SsTableOptions};
    use crate::sstable_reader::SsTable;
    use proptest::prelude::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use tempfile::tempdir;

    fn b(s: &str) -> Bytes {
        Bytes::copy_from_slice(s.as_bytes())
    }

    fn put(k: &str, v: &str) -> (Bytes, Entry) {
        (b(k), Entry::Put(b(v)))
    }

    fn del(k: &str) -> (Bytes, Entry) {
        (b(k), Entry::Delete)
    }

    // Vec se ek source.
    fn source(items: Vec<(Bytes, Entry)>) -> Box<dyn Iterator<Item = EntryResult>> {
        Box::new(items.into_iter().map(Ok))
    }

    fn collect(it: MergeIterator<'_>) -> Vec<(Bytes, Entry)> {
        it.map(|r| r.unwrap()).collect()
    }

    // Koi source nahi, ya sab khaali: khaali.
    #[test]
    fn empty_inputs() {
        assert!(collect(MergeIterator::new(vec![])).is_empty());
        assert!(collect(MergeIterator::new(vec![source(vec![]), source(vec![])])).is_empty());
    }

    // Ek hi source: jaisa hai waisa.
    #[test]
    fn single_source_passes_through() {
        let items = vec![put("a", "1"), del("b"), put("c", "3")];
        assert_eq!(
            collect(MergeIterator::new(vec![source(items.clone())])),
            items
        );
    }

    // Alag-alag keys: sorted milap.
    #[test]
    fn disjoint_sources_interleave_in_order() {
        let merged = collect(MergeIterator::new(vec![
            source(vec![put("b", "1"), put("e", "1")]),
            source(vec![put("a", "2"), put("d", "2"), put("f", "2")]),
            source(vec![put("c", "3")]),
        ]));
        let keys: Vec<Bytes> = merged.into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, vec![b("a"), b("b"), b("c"), b("d"), b("e"), b("f")]);
    }

    // Same key: sabse nayi (pehli) source jeete.
    #[test]
    fn newest_source_wins_on_duplicate_keys() {
        let merged = collect(MergeIterator::new(vec![
            source(vec![put("k", "naya")]),
            source(vec![put("k", "beech")]),
            source(vec![put("k", "purana"), put("z", "z")]),
        ]));
        assert_eq!(merged, vec![put("k", "naya"), put("z", "z")]);
    }

    // Tombstone nayi source mein ho to purani value ko dabaye, aur khud bhi bahar aaye (compaction ko chahiye).
    #[test]
    fn tombstone_shadows_older_value_and_is_emitted() {
        let merged = collect(MergeIterator::new(vec![
            source(vec![del("a"), put("c", "3")]),
            source(vec![put("a", "1"), put("b", "2")]),
        ]));
        assert_eq!(merged, vec![del("a"), put("b", "2"), put("c", "3")]);
        // Ulta: purani source mein tombstone, nayi mein value: value jeete.
        let merged = collect(MergeIterator::new(vec![
            source(vec![put("a", "naya")]),
            source(vec![del("a")]),
        ]));
        assert_eq!(merged, vec![put("a", "naya")]);
    }

    // Source ka error turant mile aur iterator band ho jaaye (aage ka data bharose ka nahi).
    #[test]
    fn error_is_surfaced_and_stops_iteration() {
        let failing: Box<dyn Iterator<Item = EntryResult>> = Box::new(
            vec![
                Ok(put("b", "1")),
                Err(StorageError::Corruption("kharab block".into())),
            ]
            .into_iter(),
        );
        let mut it = MergeIterator::new(vec![failing, source(vec![put("a", "1"), put("c", "1")])]);
        assert_eq!(it.next().unwrap().unwrap(), put("a", "1"));
        // "b" ke baad failing source ki agli entry Err hai: wahi milta hai (b ya c nahi).
        assert!(matches!(it.next(), Some(Err(StorageError::Corruption(_)))));
        assert!(it.next().is_none());
        assert!(it.next().is_none());
    }

    // Pehli hi entry par error.
    #[test]
    fn error_on_first_entry() {
        let failing: Box<dyn Iterator<Item = EntryResult>> =
            Box::new(vec![Err(StorageError::Corruption("x".into()))].into_iter());
        let mut it = MergeIterator::new(vec![failing]);
        assert!(matches!(it.next(), Some(Err(_))));
        assert!(it.next().is_none());
    }

    // Lazy: `take(3)` ke liye SSTable ke bahut kam blocks padhe jaayein.
    #[test]
    fn merge_is_lazy_over_sstables() {
        let dir = tempdir().unwrap();
        let options = SsTableOptions {
            block_size: 256,
            bloom_bits_per_key: 10,
        };
        let build = |name: &str, range: std::ops::Range<u32>, tag: &str| {
            let path = dir.path().join(name);
            let mut builder = SsTableBuilder::with_options(options);
            for i in range {
                builder
                    .add(format!("key{i:06}").as_bytes(), &Entry::Put(b(tag)))
                    .unwrap();
            }
            builder.finish(&path).unwrap();
            Arc::new(SsTable::open(&path).unwrap())
        };
        // Do tables, beech mein overlap: nayi (new) table purani (old) ko dabaye.
        let old = build("old.sst", 0..20_000, "old");
        let new = build("new.sst", 10_000..30_000, "new");
        assert!(old.block_count() > 100 && new.block_count() > 100);

        let sources: Vec<Box<dyn Iterator<Item = EntryResult>>> = vec![
            Box::new(SsTable::range_owned(&new, b"", &[0xFF])),
            Box::new(SsTable::range_owned(&old, b"", &[0xFF])),
        ];
        let first: Vec<_> = MergeIterator::new(sources)
            .take(3)
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(first.len(), 3);
        assert_eq!(first[0].0, b("key000000"));
        // Sirf shuru ke blocks padhe gaye, poori file nahi.
        assert!(old.block_reads() <= 2, "old: {}", old.block_reads());
        assert!(new.block_reads() <= 2, "new: {}", new.block_reads());

        // Poora merge: 30,000 keys, overlap wali keys par nayi value.
        let sources: Vec<Box<dyn Iterator<Item = EntryResult>>> = vec![
            Box::new(SsTable::iter_owned(&new)),
            Box::new(SsTable::iter_owned(&old)),
        ];
        let all = collect(MergeIterator::new(sources));
        assert_eq!(all.len(), 30_000);
        assert_eq!(all[5_000].1, Entry::Put(b("old")));
        assert_eq!(all[15_000].1, Entry::Put(b("new")));
        assert!(all.windows(2).all(|w| w[0].0 < w[1].0));
    }

    proptest! {
        // Random sources ka merge == purani se nayi tak BTreeMap mein daalne ka nateeja.
        #[test]
        fn merge_equals_btreemap_model(
            sources in proptest::collection::vec(
                proptest::collection::btree_map(
                    proptest::collection::vec(0u8..6, 0..3),
                    proptest::option::of(proptest::collection::vec(any::<u8>(), 0..4)),
                    0..20,
                ),
                0..6,
            )
        ) {
            // Model: purani (aakhri) se nayi (pehli) tak daalo, taaki nayi overwrite kare.
            let mut model: BTreeMap<Vec<u8>, Option<Vec<u8>>> = BTreeMap::new();
            for src in sources.iter().rev() {
                for (k, v) in src {
                    model.insert(k.clone(), v.clone());
                }
            }
            let to_entry = |v: &Option<Vec<u8>>| match v {
                Some(v) => Entry::Put(Bytes::from(v.clone())),
                None => Entry::Delete,
            };
            let boxed: Vec<Box<dyn Iterator<Item = EntryResult>>> = sources
                .iter()
                .map(|src| {
                    let items: Vec<(Bytes, Entry)> = src
                        .iter()
                        .map(|(k, v)| (Bytes::from(k.clone()), to_entry(v)))
                        .collect();
                    source(items)
                })
                .collect();
            let merged = collect(MergeIterator::new(boxed));
            let expected: Vec<(Bytes, Entry)> = model
                .iter()
                .map(|(k, v)| (Bytes::from(k.clone()), to_entry(v)))
                .collect();
            prop_assert_eq!(merged, expected);
        }
    }
}
