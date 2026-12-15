# WiseDB: repo ki files aur unka kaam

Ye file batati hai ki repo mein har file kya karti hai aur **kyun** hai.
Nayi file add karo to yahan bhi ek line jod dena.

## Folder structure

```
wisedb/
├── .gitignore
├── Cargo.toml
├── Cargo.lock
├── FILES.md
├── docs/
│   ├── README.md
│   ├── WiseDB_1_Month_Build_Plan.pdf
│   ├── setup/
│   ├── concepts/
│   ├── daily-log/
│   └── decisions/
└── crates/
    └── wisedb-storage/
        ├── Cargo.toml
        └── src/
            ├── lib.rs
            └── memtable.rs
```

## Root level

| File | Kaam | Kyun hai |
|---|---|---|
| [.gitignore](.gitignore) | Git ko batati hai ki kin files ko track nahi karna. Abhi sirf `/target` hai. | `target/` mein build ke compiled artifacts hote hain. Ye bahut bade hote hain aur har machine par dobara ban jaate hain, isliye repo mein nahi jaane chahiye. |
| [Cargo.toml](Cargo.toml) | **Workspace ka root manifest.** Batata hai ki kaun se crates is workspace ka hissa hain (`members`), aur sabke liye common `version`, `edition`, `license`. | Ek workspace mein kai crates (storage, WAL, query, ...) ek saath build/test hote hain, aur ek hi `Cargo.lock` aur `target/` share karte hain. Common settings ek jagah rakhne se baar-baar copy nahi karni padti. |
| [Cargo.lock](Cargo.lock) | Cargo khud banata hai. Isme har dependency ka **exact** version aur checksum likha hota hai. | Isse har machine par (aur CI mein) bilkul wahi versions install hote hain, to "mere yahan chal raha hai" wali dikkat nahi aati. Hand se edit mat karo. WiseDB ek binary/server banega, isliye ise commit karna recommended hai. |
| [FILES.md](FILES.md) | Ye file. Repo ka naksha. | Naye contributor (ya kuch din baad khud aap) ko jaldi samajh aaye ki kya kahan hai. |

## docs/

Docs intent ke hisaab se folders mein baante gaye hain. Index: [docs/README.md](docs/README.md).

| File | Kaam | Kyun hai |
|---|---|---|
| [docs/README.md](docs/README.md) | Docs ka index: "mujhe ye chahiye to kahan dekhun". | Sab docs ka ek entry point. |
| [docs/WiseDB_1_Month_Build_Plan.pdf](docs/WiseDB_1_Month_Build_Plan.pdf) | 1 mahine ka build plan: din-ba-din kya banana hai (Day 1 workspace, Day 2 MemTable, Day 3 WAL, ...). | Roadmap ek jagah rahe, taaki pata rahe ki aaj ka kaam bade plan mein kahan fit hota hai. |
| [docs/setup/01-windows-rust-environment.md](docs/setup/01-windows-rust-environment.md) | Windows par rustup, MSVC Build Tools, clippy, rustfmt, rust-analyzer ka step-wise setup. | Naye machine par wahi environment dobara bana sako, aur jo dikkatein aayi unse bach sako. |
| [docs/setup/02-cargo-workspace.md](docs/setup/02-cargo-workspace.md) | Cargo workspace aur pehla crate kaise bana. | Workspace ki structure ke peeche ki wajah samajhne ke liye. |
| [docs/concepts/skiplist-and-tombstone.md](docs/concepts/skiplist-and-tombstone.md) | Skiplist, MemTable, tombstone ki simple vyakhya. | Design ke "kyun" ko yaad rakhne ke liye. |
| [docs/concepts/atomics-and-ordering.md](docs/concepts/atomics-and-ordering.md) | Interior mutability, `AtomicUsize`, `Ordering::Relaxed`. | Concurrency ke concepts Rust seekhte waqt aksar uljhate hain. |
| [docs/concepts/bytes-and-lifetimes.md](docs/concepts/bytes-and-lifetimes.md) | `Bytes` ka cheap clone, `impl Iterator + 'a`, `RangeBounds` ki gotcha. | Lifetimes aur iterators ka asli udaharan. |
| [docs/daily-log/day-02-memtable.md](docs/daily-log/day-02-memtable.md) | Day 2 ka kaam: steps, tests, error aur fix, Day 3 ke liye notes. | Roz ka record, taaki kal kaam wahin se shuru ho. |
| [docs/decisions/0001-crate-name-wisedb-storage.md](docs/decisions/0001-crate-name-wisedb-storage.md) | Crate rename ka faisla aur wajah. | Faisle ke peeche ka context kho na jaaye. |

## crates/

`crates/` ke andar har folder ek alag Rust crate hai (library ya binary). Kaam ko chhote crates mein baantne se har hissa alag se test ho sakta hai aur dependencies saaf rehti hain.

### crates/wisedb-storage/ (storage engine)

| File | Kaam | Kyun hai |
|---|---|---|
| [crates/wisedb-storage/Cargo.toml](crates/wisedb-storage/Cargo.toml) | Is crate ka manifest: naam (`wisedb-storage`), aur dependencies. Version/edition/license root se aate hain (`.workspace = true`). | Cargo ko batata hai ki crate kya hai aur kya chahiye: `bytes` (cheap-clone byte buffer), `crossbeam-skiplist` (lock-free sorted map), aur sirf tests ke liye `proptest` (random-input testing). |
| [crates/wisedb-storage/src/lib.rs](crates/wisedb-storage/src/lib.rs) | Crate ka entry point. `mod memtable;` se module jodta hai aur `pub use` se `MemTable` aur `Entry` bahar ke code ko deta hai. | Rust mein `lib.rs` hi library ka root hota hai. Yahan se tay hota hai ki bahar se kya dikhega (public API) aur kya andar chhupa rahega. |
| [crates/wisedb-storage/src/memtable.rs](crates/wisedb-storage/src/memtable.rs) | In-memory sorted table (LSM tree ka pehla hissa). `Entry` enum (`Put` / `Delete` tombstone) aur `MemTable` (put, delete, get, range, approx_size, is_empty, len), saath mein unke tests. | Naye writes pehle RAM mein jaate hain kyunki wo tez hai. Jab `approx_size` ek limit paar kare, tab ise disk par SSTable ke roop mein flush kiya jaayega (Day 4). |

## Jo repo mein nahi hai (par folder mein ban jaata hai)

| Path | Kya hai | Kyun commit nahi hota |
|---|---|---|
| `target/` | `cargo build` / `cargo test` ka output (compiled code). | `.gitignore` mein hai: bahut bada aur har machine par regenerate ho jaata hai. |
