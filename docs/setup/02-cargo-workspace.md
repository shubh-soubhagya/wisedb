# 02: Cargo workspace aur pehla crate

**Goal:** `wisedb` repo mein ek Cargo workspace, jisme `wisedb-storage` crate ho.

## Step 1: Root `Cargo.toml` (workspace)

```toml
[workspace]
resolver = "2"
members = ["crates/wisedb-storage"]

[workspace.package]
version = "0.1.0"
edition = "2021"
license = "MIT OR Apache-2.0"
```

- `[workspace]` + `members`: batata hai kaun se crates is workspace ke hain.
- `resolver = "2"`: dependency features ko sahi tareeke se resolve karta hai (modern default).
- `[workspace.package]`: version/edition/license ek jagah, crates inhe `version.workspace = true` se lete hain.

**Kyun workspace:** WiseDB mein aage kai crates honge (storage, WAL, ...). Ek workspace mein ek `Cargo.lock` aur ek `target/` share hota hai, aur `cargo test --workspace` sab ko ek saath chalata hai.

## Step 2: Library crate banao

```powershell
cargo new --lib crates/wisedb-storage --vcs none
```

`--vcs none` isliye ki repo ka git pehle se hai, cargo ko naya `.git` nahi banana.

Cargo ka sample `add()` function aur test hata kar `lib.rs` ko khaali (sirf doc comment) rakha gaya.

## Step 3: `.gitignore`

```
/target
```

**Kyun:** build output bada hota hai aur har machine par regenerate hota hai.

## Step 4: Build aur test

```powershell
cargo build
cargo test
```

Dono ko MSVC linker chahiye, isliye [01-windows-rust-environment.md](01-windows-rust-environment.md) ka Step 3 pehle poora hona chahiye.

## Roz ki quality checks (PowerShell)

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p wisedb-storage
```

`-D warnings` har clippy warning ko error bana deta hai, taaki code saaf rahe.
