# 01: Windows par Rust dev environment

**Goal:** Windows 11 par Rust (stable) ka poora toolchain, MSVC linker ke saath.

## Step 1: Pehle check karo kya installed hai

```powershell
rustup --version; rustc --version; cargo --version
winget --version
```

Is machine par Rust installed nahi tha, aur `winget` available tha.

**Kyun:** jo already hai use dobara install nahi karna, aur dekhna hai ki install ka rasta (winget) khula hai ya nahi.

## Step 2: rustup install karo

```powershell
winget install --id Rustlang.Rustup -e --source winget
```

`rustup` Rust ka toolchain manager hai. Isi se `rustc` (compiler), `cargo` (build tool) aur components aate hain. Default host `x86_64-pc-windows-msvc` mila.

**Kyun rustup:** alag-alag Rust versions (stable/nightly) aur components ek jagah se manage hote hain.

## Step 3: MSVC C++ Build Tools install karo

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --source winget `
  --override "--passive --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

**Kyun:** `msvc` target par Rust ko Microsoft ka linker (`link.exe`) aur Windows SDK chahiye. Bina iske compile ho jaata hai par **link** nahi hota. Git Bash mein jo `link` milta hai wo GNU coreutils ka hai, MSVC ka nahi.

> Ye bada download hai (kai GB) aur kuch minute leta hai. UAC (admin) prompt aa sakta hai.

## Step 4: stable toolchain default karo

```powershell
rustup default stable
```

## Step 5: clippy, rustfmt, rust-analyzer

```powershell
rustup component add clippy rustfmt rust-analyzer
```

| Component | Kaam |
|---|---|
| `clippy` | Linter: galat ya bekaar patterns pakadta hai. |
| `rustfmt` | Code ko ek standard style mein format karta hai. |
| `rust-analyzer` | Editor (VS Code) ke liye autocomplete, error hints, go-to-definition. |

## Step 6: Verify

```powershell
rustc --version
cargo --version
cargo clippy --version
rustfmt --version
rust-analyzer --version
```

Is machine par nikla: `rustc 1.100.1`, `cargo 1.100.1`, clippy 0.1.100, rustfmt 1.11.0-stable, rust-analyzer 1.100.1.

## Dikkatein jo aayi

- **Installer chal raha ho aur tum `rustup` commands chala do:** `error: missing manifest in toolchain` aata hai, kyunki toolchain abhi adhoora install hua hai. Installer ke khatam hone ka wait karo, phir `rustup default stable` dobara chalao.
- **PATH:** naye install ke baad purane terminal mein `cargo` na mile to terminal band karke dobara kholo (ya `$env:Path` refresh karo). Rust `%USERPROFILE%\.cargo\bin` mein hota hai.
