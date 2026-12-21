# Day 32: Security (token auth + TLS)

**Banaya:** `auth.rs` (interceptor, constant-time compare, token file), `tls.rs`, transport/CLI/server flags (`--auth-token-file`, `--tls-cert/--tls-key/--tls-ca`, `--token-file`, `--ca-file`, `--insecure`).

**Tests:** `tests/auth.rs` (3: execute token, Raft RPC protected, auth band to khula), `tests/tls.rs` (3: sahi CA, plaintext mana, galat CA mana; certs `rcgen` se), `tests/cluster.rs` (+2: token wala cluster banta hai aur bina-token client mana, 3-node cluster TLS + token par replicate), `auth.rs` unit (2).

**Mutations (confirmed laage):** interceptor mein token compare hata diya -> execute + Raft auth tests fail; transport token nahi lagata -> token cluster test fail (leader nahi chuna jaata, 30 s timeout); transport TLS config nahi lagata -> TLS cluster test fail.

**Galti pakdi:** pehli mutation (raft test) se pata chala ki Raft test sirf "token missing" check karta tha; galat token ka case jodha. Ek mutation script ne bhi line match nahi ki thi (`cargo fmt` ne line tod di thi); dobara sahi laga kar check kiya.

**Asli binaries se smoke (openssl cert):** sahi TLS+token se rows; token nahi / galat -> `auth fail`; plaintext -> transport error; `0.0.0.0` bina token -> start mana.

**Limits:** dekho [concepts/security.md](../concepts/security.md).
