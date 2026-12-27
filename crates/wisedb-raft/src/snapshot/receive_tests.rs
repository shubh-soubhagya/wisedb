//! Lene wale ki har jaanch alag se. Error ka text poora milaya jaata hai: warna ek jaanch hata bhi do to aage wali koi
//! doosri jaanch wahi kharab data pakad leti hai aur test ko pata nahi chalta.

use tempfile::TempDir;
use wisedb_exec::{QueryResult, Session as ExecSession};
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

use super::*;

const CHUNK: usize = 1000;

fn open(dir: &Path) -> Executor {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap();
    Executor::new(ModelDb::new(mgr))
}

fn run(exec: &Executor, text: &str) -> Option<QueryResult> {
    let lang = Language::from_toml(include_str!("../../../../lang/test.lang.toml")).unwrap();
    exec.execute(&mut ExecSession::new(), lang.parse(text).unwrap())
        .ok()
}

// Ek asli checkpoint (300 rows, kai tukdon ki SSTable) aur use lene wala khaali node.
struct Rig {
    _dir: TempDir,
    target: Executor,
    snaps: Arc<Snapshots>,
    begin: Begin,
    // (naam, bytes), `begin.files` ke kram mein.
    files: Vec<(String, Vec<u8>)>,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let source = open(&dir.path().join("a"));
        run(
            &source,
            "kw_make kw_tbl t ( id t_int, v t_text ) kw_key ( id )",
        )
        .unwrap();
        for i in 0..300 {
            let text = format!("kw_put t ( id, v ) kw_rows ( {i}, '{}' )", "x".repeat(40));
            run(&source, &text).unwrap();
        }
        let applied = serde_json::json!({
            "log_id": log_id(7),
            "membership": openraft::type_config::alias::StoredMembershipOf::<TypeConfig>::default(),
            "now": 5,
        });
        let mut t = source.db().begin();
        t.meta_put(APPLIED, &serde_json::to_vec(&applied).unwrap())
            .unwrap();
        t.commit().unwrap();
        let idle = Duration::from_secs(600);
        let sender = Snapshots::new(&dir.path().join("a"), CHUNK, idle, 5);
        let out = sender.outgoing(&source).unwrap().unwrap();
        let list = out.materialize().unwrap();
        let files = list
            .iter()
            .map(|f| (f.name.clone(), fs::read(&f.path).unwrap()))
            .collect();
        let begin = Begin::new(VoteOf::<TypeConfig>::new_committed(1, 1), &out, list);
        let target = open(&dir.path().join("b"));
        let snaps = Snapshots::new(&dir.path().join("b"), CHUNK, idle, 5);
        Self {
            _dir: dir,
            target,
            snaps,
            begin,
            files,
        }
    }

    // `snap_begin`, badli hui ya asli list ke saath.
    fn start(&self) -> u64 {
        let payload = serde_json::to_vec(&self.begin).unwrap();
        let own = VoteOf::<TypeConfig>::new(0, 0);
        let reply = self.snaps.begin(&self.target, own, &payload).unwrap();
        assert!(reply.done.is_none());
        reply.session
    }

    fn table(&self) -> usize {
        self.files
            .iter()
            .position(|(n, _)| n.ends_with(".sst"))
            .unwrap()
    }

    // Ek poori file sahi crc ke saath.
    fn send(&self, session: u64, index: usize) -> Result<(), String> {
        let bytes = &self.files[index].1;
        let mut from = 0;
        while from < bytes.len() {
            let to = bytes.len().min(from + CHUNK);
            let crc = crc32fast::hash(&bytes[..to]);
            self.snaps
                .chunk(&message(session, index, from, &bytes[from..to], crc))?;
            from = to;
        }
        Ok(())
    }

    fn send_all(&self, session: u64) {
        for n in 0..self.files.len() {
            self.send(session, n).unwrap();
        }
    }

    fn finish_error(&self, session: u64) -> String {
        match self.snaps.finish(&self.target, session) {
            Ok(_) => panic!("snapshot maan liya gaya"),
            Err(e) => e,
        }
    }

    // Kuch nahi badla: na live data, na folder mein nayi table.
    fn assert_untouched(&self) {
        assert!(run(&self.target, "kw_get id kw_from t").is_none());
        let db = self.target.db().manager().engine().inner().dir().to_owned();
        let tables = fs::read_dir(db)
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().ends_with(".sst")
            })
            .count();
        assert_eq!(tables, 0);
    }
}

fn log_id(index: u64) -> openraft::type_config::alias::LogIdOf<TypeConfig> {
    openraft::LogId::new(VoteOf::<TypeConfig>::new_committed(1, 1).leader_id, index)
}

// Sahi header wala tukda; `file_crc` caller deta hai.
fn message(session: u64, file: usize, offset: usize, data: &[u8], file_crc: u32) -> Vec<u8> {
    let mut m = vec![STREAM_VERSION];
    m.extend_from_slice(&session.to_le_bytes());
    m.extend_from_slice(&(file as u32).to_le_bytes());
    m.extend_from_slice(&(offset as u64).to_le_bytes());
    m.extend_from_slice(&file_crc.to_le_bytes());
    m.extend_from_slice(&[0; 4]);
    m.extend_from_slice(data);
    let crc = chunk_crc(&m);
    m[25..29].copy_from_slice(&crc.to_le_bytes());
    m
}

fn bad(why: &str) -> Result<(), String> {
    Err(format!("snapshot ka tukda galat: {why}"))
}

#[test]
fn a_good_snapshot_passes_every_check() {
    let rig = Rig::new();
    let session = rig.start();
    rig.send_all(session);
    let (_, snapshot) = rig.snaps.finish(&rig.target, session).unwrap();
    assert_eq!(snapshot.meta.last_log_id, Some(log_id(7)));
    // Jaanch paar, par install Raft karega: tab tak kuch nahi dikhta.
    drop(snapshot);
    rig.assert_untouched();
}

#[test]
fn a_flipped_byte_is_caught_by_the_chunk_crc_at_once() {
    let rig = Rig::new();
    let (session, n) = (rig.start(), rig.table());
    let bytes = &rig.files[n].1;
    assert!(bytes.len() > 2 * CHUNK, "pehla tukda aakhri na ho");
    let mut m = message(
        session,
        n,
        0,
        &bytes[..CHUNK],
        crc32fast::hash(&bytes[..CHUNK]),
    );
    m[CHUNK_HEADER + 10] ^= 1;
    assert_eq!(rig.snaps.chunk(&m), bad("crc nahi mila"));
    // Header bhi crc ke andar hai.
    let mut m = message(
        session,
        n,
        0,
        &bytes[..CHUNK],
        crc32fast::hash(&bytes[..CHUNK]),
    );
    m[21] ^= 1;
    assert_eq!(rig.snaps.chunk(&m), bad("crc nahi mila"));
    rig.send_all(session);
    assert!(rig.snaps.finish(&rig.target, session).is_ok());
}

// Har tukda apne aap mein sahi, par file ka jod bhejne wale se alag.
#[test]
fn a_wrong_whole_file_crc_is_rejected_although_each_chunk_is_fine() {
    let rig = Rig::new();
    let (session, n) = (rig.start(), rig.table());
    let bytes = &rig.files[n].1;
    let mut from = 0;
    while from + CHUNK < bytes.len() {
        let data = &bytes[from..from + CHUNK];
        rig.snaps
            .chunk(&message(session, n, from, data, 0))
            .unwrap();
        from += CHUNK;
    }
    let last = message(session, n, from, &bytes[from..], !crc32fast::hash(bytes));
    assert_eq!(rig.snaps.chunk(&last), bad("poori file ka crc nahi mila"));
    rig.send_all(session);
    assert!(rig.snaps.finish(&rig.target, session).is_ok());
}

// Bhejne wale ki disk par hi block kharab: dono crc milte hain, table khulti bhi hai, sirf `verify` pakadta hai.
#[test]
fn a_table_with_a_bad_block_is_rejected_although_every_crc_matches() {
    let mut rig = Rig::new();
    let (session, n) = (rig.start(), rig.table());
    let name = rig.files[n].0.clone();
    rig.files[n].1[20] ^= 1;
    let copy = rig._dir.path().join("copy.sst");
    fs::write(&copy, &rig.files[n].1).unwrap();
    let why = SsTable::open(&copy)
        .expect("dhaancha sahi hai, sirf block kharab")
        .verify()
        .unwrap_err();
    assert_eq!(rig.send(session, n), bad(&format!("{name}: {why}")));
    // File poori nahi maani gayi: sahi bytes dobara chalte hain.
    rig.files[n].1[20] ^= 1;
    rig.send_all(session);
    assert!(rig.snaps.finish(&rig.target, session).is_ok());
}

#[test]
fn a_chunk_past_the_announced_size_is_rejected() {
    let rig = Rig::new();
    let (session, n) = (rig.start(), rig.table());
    let mut long = rig.files[n].1.clone();
    long.push(0);
    let m = message(session, n, 0, &long, crc32fast::hash(&long));
    assert_eq!(rig.snaps.chunk(&m), bad("batayi size se zyada"));
}

#[test]
fn an_incomplete_snapshot_is_not_finished_and_can_continue() {
    let rig = Rig::new();
    let session = rig.start();
    let last = rig.files.len() - 1;
    for n in 0..last {
        rig.send(session, n).unwrap();
    }
    assert_eq!(rig.finish_error(session), "snapshot adhoora hai");
    rig.assert_untouched();
    rig.send(session, last).unwrap();
    assert!(rig.snaps.finish(&rig.target, session).is_ok());
}

#[test]
fn the_manifest_and_the_sent_tables_must_match() {
    // Ek sahi table jise manifest nahi ginata.
    let mut rig = Rig::new();
    let extra = ("999999.sst".to_string(), rig.files[rig.table()].1.clone());
    rig.begin
        .files
        .push((extra.0.clone(), extra.1.len() as u64));
    rig.files.push(extra);
    let session = rig.start();
    rig.send_all(session);
    assert_eq!(
        rig.finish_error(session),
        "snapshot ka manifest aur files mel nahi khaate"
    );
    rig.assert_untouched();
    // Ulta: manifest jo table ginata hai wo aayi hi nahi. Use checkpoint kholna hi pakad leta hai.
    let mut rig = Rig::new();
    let n = rig.table();
    rig.begin.files.remove(n);
    rig.files.remove(n);
    let session = rig.start();
    rig.send_all(session);
    rig.finish_error(session);
    rig.assert_untouched();
}

#[test]
fn the_marker_inside_the_data_must_be_the_announced_log_id() {
    let mut rig = Rig::new();
    rig.begin.meta.last_log_id = Some(log_id(8));
    let session = rig.start();
    rig.send_all(session);
    assert_eq!(
        rig.finish_error(session),
        "snapshot ka marker aur meta alag hain"
    );
    rig.assert_untouched();
}

// Bhejne wala: log purge sirf nayi pragati par rukta hai, usi jagah tak baar baar pahunchne par nahi.
#[test]
fn only_new_progress_defers_the_log_purge() {
    let dir = tempfile::tempdir().unwrap();
    let source = open(dir.path());
    let mut t = source.db().begin();
    let applied = serde_json::json!({
        "log_id": log_id(7),
        "membership": openraft::type_config::alias::StoredMembershipOf::<TypeConfig>::default(),
        "now": 5,
    });
    t.meta_put(APPLIED, &serde_json::to_vec(&applied).unwrap())
        .unwrap();
    t.commit().unwrap();
    let idle = Duration::from_secs(2);
    let snaps = Snapshots::new(dir.path(), CHUNK, idle, 5);
    let matched = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&matched);
    snaps.watch(move || (100, BTreeMap::from([(2, *lock(&seen))])));
    let out = snaps.outgoing(&source).unwrap().unwrap();
    let wait_idle = || {
        let end = Instant::now() + Duration::from_secs(30);
        while snaps.defer_purge() {
            assert!(Instant::now() < end, "rok kabhi nahi hati");
            std::thread::yield_now();
        }
    };
    assert!(!snaps.defer_purge());
    snaps.sending(2, &out);
    snaps.sent_chunk(2, &out, 1000);
    assert!(snaps.defer_purge());
    wait_idle();
    // Wahi checkpoint dobara, wahin tak: rok wapas nahi aati.
    snaps.sending(2, &out);
    snaps.sent_chunk(2, &out, 500);
    snaps.sent_chunk(2, &out, 1000);
    assert!(!snaps.defer_purge());
    // Aage badha.
    snaps.sent_chunk(2, &out, 1500);
    assert!(snaps.defer_purge());
    // Lag gaya: ab log se barabari tak, phir rok khatam.
    snaps.sent(2, &out, 0);
    *lock(&matched) = Some(50);
    assert!(snaps.defer_purge());
    *lock(&matched) = Some(95);
    assert!(!snaps.defer_purge());
}
