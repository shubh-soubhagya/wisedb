//! WiseDB MemTable: LSM tree ka pehla hissa, ek in-memory sorted map.
//!
//! Naye writes pehle yahan aate hain (RAM mein, fast). Jab ye bhar jaata hai
//! tab isse disk par SSTable bana kar flush kiya jaayega (wo Day 4 ka kaam hai).

// Bound: range ka ek kinara inclusive hai ya exclusive, ye batane ke liye.
use std::ops::Bound;
// AtomicUsize: lock ke bina thread-safe counter; Ordering: batata hai memory ordering kitni strict ho.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

// Bytes: cheap-clone wala byte buffer (clone par sirf refcount badhta hai, copy nahi hoti).
use bytes::Bytes;
// SkipMap: lock-free concurrent sorted map.
use crossbeam_skiplist::SkipMap;

/// MemTable ke andar ek key ki value ka roop: ya to asli value, ya delete ka nishaan.
///
/// `Delete` ek *tombstone* hai. Hum delete par key ko map se hatate nahi, balki
/// ye marker likhte hain.
///
/// KYON key hata dena galat hoga: maan lo key `"a"` purani SSTable (disk) mein
/// pehle se maujood hai. Agar hum MemTable se `"a"` bas hata dein, to read par
/// MemTable mein `"a"` milega hi nahi, aur read neeche SSTable tak chali jaayegi
/// jahan purani value mil jaayegi. Yaani deleted key wapas zinda dikhne lagegi.
/// Tombstone ka matlab hai "yahin ruko, ye key delete ho chuki hai".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// Key ki asli value.
    Put(Bytes),
    /// Tombstone: key delete ho chuki hai.
    Delete,
}

/// In-memory sorted key-value table (LSM tree ki MemTable).
///
/// Saare methods `&self` lete hain, isliye `Arc<MemTable>` ko kai threads
/// ke beech bina `Mutex` ke share kiya ja sakta hai.
///
/// KYON `SkipMap` aur `BTreeMap + RwLock` nahi:
/// - `BTreeMap` thread-safe nahi hai, to use `RwLock` mein lapetna padta.
/// - `RwLock` mein har write poora map lock karta hai, to writers ek doosre
///   ko rokte hain aur readers bhi writer ke saath ruk jaate hain.
/// - `SkipMap` lock-free hai: kai threads ek saath insert/read kar sakte hain
///   bina ek doosre ka intezaar kiye, aur data phir bhi sorted rehta hai
///   (range scan ke liye zaroori).
#[derive(Debug, Default)]
pub struct MemTable {
    // Sorted map: key (bytes) -> Entry. Key ordering bytes ke lexicographic order se hoti hai.
    map: SkipMap<Bytes, Entry>,
    // Ab tak likhe gaye key+value bytes ka andaaza; flush kab karna hai ye isse decide hoga.
    approx_size: AtomicUsize,
}

impl MemTable {
    /// Ek naya khaali MemTable banata hai.
    pub fn new() -> Self {
        // Default mein map khaali aur size 0 hota hai, to alag se likhne ki zaroorat nahi.
        Self::default()
    }

    /// `key` ke liye `value` likhta hai. Key pehle se ho to value overwrite ho jaati hai.
    pub fn put(&self, key: Bytes, value: Bytes) {
        // Size pehle hi nikaal lete hain kyunki neeche key/value move ho jaayenge.
        let added = key.len() + value.len();
        // `insert` &self par chalta hai (interior mutability), purani value replace kar deta hai.
        self.map.insert(key, Entry::Put(value));
        // Counter badhao. Relaxed kaafi hai: ye sirf ek andaaza hai, kisi doosre data ko
        // is counter ke saath order mein dikhana zaroori nahi.
        self.approx_size.fetch_add(added, Ordering::Relaxed);
    }

    /// Aane wale `bytes` (key + value) abhi size mein gin lo; data baad mein [`MemTable::insert_counted`] se aata hai.
    /// Isse freeze ka faisla insert se pehle ho sakta hai.
    pub(crate) fn reserve(&self, bytes: usize) {
        self.approx_size.fetch_add(bytes, Ordering::Relaxed);
    }

    /// `put` / `delete` jaisa, par size nahi badhata (pehle [`MemTable::reserve`] ho chuka).
    pub(crate) fn insert_counted(&self, key: Bytes, entry: Entry) {
        self.map.insert(key, entry);
    }

    /// `key` ko delete karta hai, tombstone likh kar (key map se hatayi nahi jaati).
    pub fn delete(&self, key: Bytes) {
        // Tombstone mein value nahi hoti, isliye sirf key ki length judti hai.
        let added = key.len();
        // Key ke saamne `Delete` marker rakh do, purani entry overwrite ho jaayegi.
        self.map.insert(key, Entry::Delete);
        // Same Relaxed logic jo `put` mein samjhaya.
        self.approx_size.fetch_add(added, Ordering::Relaxed);
    }

    /// `key` ki current entry lautata hai: `Some(Put)`, `Some(Delete)` (tombstone), ya `None`.
    ///
    /// `None` ka matlab hai MemTable ko is key ke baare mein kuch nahi pata, isliye
    /// caller ko neeche SSTables mein dhoondhna chahiye. `Some(Delete)` ka matlab
    /// hai key pakka delete hai, aage dhoondhne ki zaroorat nahi.
    pub fn get(&self, key: &[u8]) -> Option<Entry> {
        // `Bytes: Borrow<[u8]>` hai, isliye &[u8] se seedha lookup ho jaata hai (alloc nahi).
        // `.value().clone()` isliye ki skiplist ke andar ki value ka reference bahar nahi de sakte.
        self.map.get(key).map(|e| e.value().clone())
    }

    /// `start` (inclusive) se `end` (exclusive) tak ki entries sorted order mein deta hai.
    ///
    /// Tombstones bhi yahan dikhte hain (`Entry::Delete`), kyunki merge karte waqt
    /// upar wale layers ko neeche ki purani values dabani hoti hain.
    /// Agar `start >= end` ho to khaali iterator milta hai.
    ///
    /// Lifetime `'a` isliye explicit hai ki iterator `self` ke saath-saath `start`
    /// aur `end` slices ko bhi borrow karta hai; teeno itne der tak zinda rehne chahiye.
    pub fn range<'a>(
        &'a self,
        start: &'a [u8],
        end: &'a [u8],
    ) -> impl Iterator<Item = (Bytes, Entry)> + 'a {
        // `start > end` par skiplist range panic kar sakti hai, isliye khaali range yahin rok do.
        // `start..end` yahan nahi chalta: Range<&T> ka RangeBounds impl sirf Sized T ke liye hai
        // aur [u8] unsized hai. Isliye Bound ka tuple use karte hain (start inclusive, end exclusive).
        let bounds = (Bound::Included(start), Bound::Excluded(end));
        let inner = (start < end).then(|| self.map.range::<[u8], _>(bounds));
        // Option -> iterator (0 ya 1 item), phir flatten se andar ka range iterator mil jaata hai.
        // Is tarah dono raaste (khaali / non-khaali) ek hi type ke hote hain.
        inner
            .into_iter()
            .flatten()
            // Owned (key, entry) bahar dete hain; Bytes clone sasta hai (sirf refcount).
            .map(|e| (e.key().clone(), e.value().clone()))
    }

    /// Poori MemTable sorted order mein deta hai (`range` ki tarah, par bina bounds ke).
    ///
    /// Tombstones (`Entry::Delete`) bhi aate hain. Day 4 mein flush isi se
    /// MemTable ko SSTable file mein likhega.
    pub fn iter(&self) -> impl Iterator<Item = (Bytes, Entry)> + '_ {
        // `SkipMap::iter` pehli key se aakhri tak chalta hai, aur skiplist sorted hai.
        // Owned (key, entry) bahar dete hain; Bytes clone sasta hai (sirf refcount).
        self.map
            .iter()
            .map(|e| (e.key().clone(), e.value().clone()))
    }

    /// `lower` bound ke andar aur `end` (exclusive) se pehle ki pehli `n` entries (kam hon to utni hi). `end = None` ka
    /// matlab koi had nahi.
    ///
    /// Ye `MemTableCursor` ka building block hai: koi borrow ya iterator zinda nahi rehta. Skiplist mein agli entry
    /// pichhli se judi hoti hai, to O(log n) search poori batch mein sirf ek baar lagti hai.
    pub fn first_n_in(
        &self,
        lower: Bound<&[u8]>,
        end: Option<&[u8]>,
        n: usize,
    ) -> Vec<(Bytes, Entry)> {
        // Ulti ya khaali range par skiplist range panic kar sakti hai, isliye pehle hi rok do.
        if let (Bound::Included(l) | Bound::Excluded(l), Some(e)) = (lower, end) {
            if l >= e {
                return Vec::new();
            }
        }
        let upper = end.map_or(Bound::Unbounded, Bound::Excluded);
        self.map
            .range::<[u8], _>((lower, upper))
            .take(n)
            .map(|e| (e.key().clone(), e.value().clone()))
            .collect()
    }

    /// Ab tak likhe gaye key+value bytes ka andaaza.
    ///
    /// Overwrite ya delete par purani entry ke bytes ghataye nahi jaate, isliye
    /// ye asli memory se zyada ho sakta hai. Flush ka faisla lene ke liye ye theek hai.
    pub fn approx_size(&self) -> usize {
        // Relaxed load: ek thoda purana andaaza bhi chalega.
        self.approx_size.load(Ordering::Relaxed)
    }

    /// `true` agar MemTable mein koi entry (tombstone bhi) nahi hai.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Entries ki ginti (tombstones milakar).
    ///
    /// Ye O(1) hai: `SkipMap` andar ek atomic counter rakhta hai, ginne ke liye
    /// list par chalna nahi padta. Dhyan: jab doosre threads ek saath likh rahe hon
    /// tab ye sirf andaaza hai (counter `Relaxed` hai); likhna rukne par exact hota hai.
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

/// MemTable ke upar ek **owned** cursor: `start` (inclusive) se `end` (exclusive) tak sorted order mein.
///
/// `range`/`iter` iterator MemTable ko borrow karte hain, isliye unhe `Db` ke scan jaise lambe samay tak chalne
/// wale iterator mein rakhna mushkil hai. Ye cursor `Arc<MemTable>` ka malik hai aur "pichhli key ke baad" ki entries
/// batches mein uthata hai (1, 2, 4 ... `MAX_CURSOR_BATCH`).
///
/// Dhyan: ye concurrent writes ko dekh sakta hai. Uthayi ja chuki batch ke aage (badi key par) koi naya write aaye to wo
/// dikhega; peeche ya batch ke beech aaye to nahi. Snapshot isolation MVCC layer deti hai: uske `read_ts` tak ke saare
/// versions scan shuru hone se pehle hi MemTable mein hote hain, to batch se kuch chhoot nahi sakta.
#[derive(Debug)]
pub struct MemTableCursor {
    // Jis MemTable par chal rahe hain (Arc se zinda rakhta hai).
    mem: Arc<MemTable>,
    // Agli entry is bound ke baad se dhoondho. Shuru mein start (inclusive), phir pichhli key (exclusive).
    lower: Bound<Bytes>,
    // Ye aur isse badi keys par ruk jao.
    end: Option<Bytes>,
    // Ek saath nikaali hui entries jo abhi di nahi gayi.
    ready: std::vec::IntoIter<(Bytes, Entry)>,
    // Agli baar kitni entries ek saath nikaalni hain.
    batch: usize,
}

// Ek baar mein adhiktam itni entries. 1 se shuru hokar dugna hota hai, taaki ek-key wala read faltu entries na uthaye.
const MAX_CURSOR_BATCH: usize = 128;

impl MemTableCursor {
    /// `start` (inclusive) se `end` (exclusive) tak ka cursor. `start >= end` par khaali.
    pub fn new(mem: Arc<MemTable>, start: &[u8], end: &[u8]) -> Self {
        Self {
            mem,
            lower: Bound::Included(Bytes::copy_from_slice(start)),
            end: Some(Bytes::copy_from_slice(end)),
            ready: Vec::new().into_iter(),
            batch: 1,
        }
    }
}

impl Iterator for MemTableCursor {
    type Item = (Bytes, Entry);

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(item) = self.ready.next() {
            return Some(item);
        }
        // Bound<Bytes> ko Bound<&[u8]> mein badlo (koi copy nahi).
        let lower = match &self.lower {
            Bound::Included(b) => Bound::Included(b.as_ref()),
            Bound::Excluded(b) => Bound::Excluded(b.as_ref()),
            Bound::Unbounded => Bound::Unbounded,
        };
        let found = self.mem.first_n_in(lower, self.end.as_deref(), self.batch);
        match found.last() {
            // Agli baar is batch ki aakhri key ke baad se.
            Some((key, _)) => self.lower = Bound::Excluded(key.clone()),
            // Khatam: dobara kabhi kuch na do, chahe naye writes aa jaayein.
            None => self.end = Some(Bytes::new()),
        }
        self.batch = (self.batch * 2).min(MAX_CURSOR_BATCH);
        self.ready = found.into_iter();
        self.ready.next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::BTreeMap;

    // Test mein baar-baar &str se Bytes banane ka chhota helper.
    fn b(s: &str) -> Bytes {
        // copy_from_slice: str ke bytes ki apni copy banata hai.
        Bytes::copy_from_slice(s.as_bytes())
    }

    // Test 1: put karo, phir wahi value wapas milni chahiye.
    #[test]
    fn put_then_get() {
        let mt = MemTable::new();
        mt.put(b("k"), b("v"));
        assert_eq!(mt.get(b"k"), Some(Entry::Put(b("v"))));
    }

    // Test 2: same key do baar likho, aakhri value jeetni chahiye.
    #[test]
    fn overwrite_returns_last_value() {
        let mt = MemTable::new();
        mt.put(b("k"), b("pehli"));
        mt.put(b("k"), b("doosri"));
        assert_eq!(mt.get(b"k"), Some(Entry::Put(b("doosri"))));
        // Ek hi key hai, isliye len 1 hi rehni chahiye.
        assert_eq!(mt.len(), 1);
    }

    // Test 3: delete ke baad get ko tombstone milna chahiye, None nahi.
    #[test]
    fn delete_leaves_tombstone() {
        let mt = MemTable::new();
        mt.put(b("k"), b("v"));
        mt.delete(b("k"));
        assert_eq!(mt.get(b"k"), Some(Entry::Delete));
    }

    // Test 4: jo key kabhi likhi hi nahi, uspar None.
    #[test]
    fn missing_key_is_none() {
        let mt = MemTable::new();
        mt.put(b("a"), b("1"));
        assert_eq!(mt.get(b"zzz"), None);
    }

    // Test 5: range scan sorted order mein ho aur end exclusive ho.
    #[test]
    fn range_is_sorted_and_end_exclusive() {
        let mt = MemTable::new();
        // Jaan-boojh kar ulte/ahe-chhote order mein daal rahe hain, sorting MemTable ko karni hai.
        for k in ["d", "a", "c", "b", "e"] {
            mt.put(b(k), b(k));
        }
        // "b" se "d" tak: "b" aur "c" aane chahiye, "d" nahi (end exclusive).
        let keys: Vec<Bytes> = mt.range(b"b", b"d").map(|(k, _)| k).collect();
        assert_eq!(keys, vec![b("b"), b("c")]);
        // start >= end par khaali iterator aur koi panic nahi.
        assert_eq!(mt.range(b"d", b"b").count(), 0);
    }

    // Cursor: sorted, end exclusive, ulti range khaali, aur khatam hone ke baad naye writes se zinda nahi hota.
    #[test]
    fn cursor_walks_sorted_and_stays_finished() {
        let mt = Arc::new(MemTable::new());
        for k in ["d", "a", "c", "b", "e"] {
            mt.put(b(k), b(k));
        }
        mt.delete(b("cc"));
        let keys: Vec<Bytes> = MemTableCursor::new(Arc::clone(&mt), b"b", b"e")
            .map(|(k, _)| k)
            .collect();
        assert_eq!(keys, vec![b("b"), b("c"), b("cc"), b("d")]);
        assert_eq!(MemTableCursor::new(Arc::clone(&mt), b"d", b"b").count(), 0);
        assert_eq!(MemTableCursor::new(Arc::clone(&mt), b"d", b"d").count(), 0);
        // Cursor khatam hone ke baad naya write aaye to bhi None hi rahe (fused).
        let mut cursor = MemTableCursor::new(Arc::clone(&mt), b"a", b"z");
        assert_eq!(cursor.by_ref().count(), 6);
        mt.put(b("zz0"), b("late"));
        assert!(cursor.next().is_none());
        // Chalte cursor ko aage ki key par naya write dikh sakta hai (jab tak us jagah ki batch nikli na ho).
        let mut live = MemTableCursor::new(Arc::clone(&mt), b"a", b"zzz");
        assert_eq!(live.next().unwrap().0, b("a"));
        mt.put(b("a5"), b("new"));
        assert_eq!(live.next().unwrap().0, b("a5"));
    }

    // Batches (1, 2, 4 ... MAX_CURSOR_BATCH) ke jod par koi key na chhoote na dohraye, aur `end` batch ke beech bhi mane.
    #[test]
    fn cursor_batches_join_without_gaps() {
        let mt = Arc::new(MemTable::new());
        let key = |i: usize| Bytes::from(format!("k{i:05}"));
        for i in 0..1000 {
            mt.put(key(i), key(i));
        }
        for (from, to) in [(0, 1000), (0, 1), (3, 130), (1, 256), (500, 999)] {
            let got: Vec<Bytes> = MemTableCursor::new(Arc::clone(&mt), &key(from), &key(to))
                .map(|(k, _)| k)
                .collect();
            assert_eq!(got, (from..to).map(key).collect::<Vec<_>>(), "{from}..{to}");
        }
    }

    // Test 5b: iter() poori table sorted order mein de, tombstone samet.
    #[test]
    fn iter_returns_everything_sorted() {
        let mt = MemTable::new();
        // Ulte order mein daalo; sorting MemTable ko karni hai.
        mt.put(b("c"), b("3"));
        mt.put(b("a"), b("1"));
        mt.delete(b("b"));
        let all: Vec<(Bytes, Entry)> = mt.iter().collect();
        assert_eq!(
            all,
            vec![
                (b("a"), Entry::Put(b("1"))),
                (b("b"), Entry::Delete),
                (b("c"), Entry::Put(b("3"))),
            ]
        );
        // Khaali table par iter() bhi khaali.
        assert_eq!(MemTable::new().iter().count(), 0);
    }

    // Test 6: size put ke baad badhe; naya MemTable khaali ho.
    #[test]
    fn approx_size_grows_and_new_is_empty() {
        let mt = MemTable::new();
        assert!(mt.is_empty());
        assert_eq!(mt.approx_size(), 0);
        mt.put(b("key"), b("value"));
        assert!(!mt.is_empty());
        // 3 (key) + 5 (value) = 8 bytes.
        assert_eq!(mt.approx_size(), 8);
        // Delete par sirf key ke 3 bytes aur judte hain.
        mt.delete(b("key"));
        assert_eq!(mt.approx_size(), 11);
    }

    // Test 7: 8 threads, har ek 1000 unique keys; baad mein saari 8000 milni chahiye.
    #[test]
    fn concurrent_puts_from_many_threads() {
        const THREADS: usize = 8;
        const PER_THREAD: usize = 1000;
        let mt = MemTable::new();
        // scope: threads scope ke andar hi join ho jaate hain, isliye &mt seedha borrow ho sakta hai.
        std::thread::scope(|s| {
            for t in 0..THREADS {
                // Reference alag variable mein, taaki `move` closure sirf reference le jaaye.
                let mt = &mt;
                s.spawn(move || {
                    for i in 0..PER_THREAD {
                        // Thread id key mein hai, isliye kisi do threads ki key takrati nahi.
                        mt.put(b(&format!("t{t}-k{i}")), b("v"));
                    }
                });
            }
        });
        // Koi write kho nahi gaya: total ginti poori.
        assert_eq!(mt.len(), THREADS * PER_THREAD);
        // Aur har ek key sach mein padhi ja sakti hai.
        for t in 0..THREADS {
            for i in 0..PER_THREAD {
                assert_eq!(
                    mt.get(format!("t{t}-k{i}").as_bytes()),
                    Some(Entry::Put(b("v")))
                );
            }
        }
    }

    // Test 8 (bonus): random operations ke baad MemTable ka output BTreeMap model se match kare.
    // Ek simple operation: key ke saath put (value ke saath) ya delete.
    #[derive(Clone, Debug)]
    enum Op {
        Put(Vec<u8>, Vec<u8>),
        Delete(Vec<u8>),
    }

    // Operations banane ki strategy.
    fn op_strategy() -> impl Strategy<Value = Op> {
        // Key ke bytes 0..8 aur length 0..4: chhota space, taaki keys bar-bar takrayein
        // (overwrite aur delete-after-put jaise interesting cases milein).
        let key = proptest::collection::vec(0u8..8, 0..4);
        let val = proptest::collection::vec(any::<u8>(), 0..8);
        prop_oneof![
            (key.clone(), val).prop_map(|(k, v)| Op::Put(k, v)),
            key.prop_map(Op::Delete),
        ]
    }

    proptest! {
        #[test]
        fn matches_btreemap_model(ops in proptest::collection::vec(op_strategy(), 0..100)) {
            let mt = MemTable::new();
            // Model: seedha-saadha BTreeMap, jo sahi jawab ka reference hai.
            let mut model: BTreeMap<Vec<u8>, Entry> = BTreeMap::new();
            for op in ops {
                match op {
                    Op::Put(k, v) => {
                        model.insert(k.clone(), Entry::Put(Bytes::from(v.clone())));
                        mt.put(Bytes::from(k), Bytes::from(v));
                    }
                    Op::Delete(k) => {
                        model.insert(k.clone(), Entry::Delete);
                        mt.delete(Bytes::from(k));
                    }
                }
            }
            // Saari keys ke bytes < 8 hain, isliye [0xFF] har key se bada hai: ye poori range cover karta hai.
            let actual: Vec<(Vec<u8>, Entry)> =
                mt.range(&[], &[0xFF]).map(|(k, e)| (k.to_vec(), e)).collect();
            let expected: Vec<(Vec<u8>, Entry)> =
                model.iter().map(|(k, e)| (k.clone(), e.clone())).collect();
            prop_assert_eq!(actual, expected);
            // Point lookups bhi model se match karein.
            for (k, e) in &model {
                prop_assert_eq!(mt.get(k), Some(e.clone()));
            }
        }
    }
}
