# Security: token auth + TLS

**Kya hai:**
- **Token auth:** har RPC (`Execute` aur `Raft`) par `authorization: Bearer <token>`. Server `--auth-token-file <file>` se token padhta hai (file mein, command line par nahi, taaki process list mein na dikhe; kam se kam 16 characters). Compare constant-time. Galat/missing token par `UNAUTHENTICATED` ("auth fail", wajah nahi batata). Cluster mein sab nodes ek hi token; peers bhi Raft RPC par wahi bhejte hain.
- **TLS (rustls):** server `--tls-cert <pem> --tls-key <pem>`; clients aur peers `--tls-ca <pem>` (server) / `--ca-file <pem>` (CLI) se server ka certificate verify karte hain. TLS par peer addresses `https://` ban jaate hain. Certificate mein wahi IP/naam (SAN) hona chahiye jis se connect karte ho.
- **Safe default:** token ke bina server sirf loopback par chalta hai; non-loopback address par token do ya `--insecure`. Token ho par TLS na ho aur address non-loopback ho to chetavni (token plaintext jaata hai).

**Chalane ka tareeka:**
```powershell
cargo run --release -p wisedb-server -- --data d1 --lang lang/test.lang.toml --addr 127.0.0.1:7878 --auth-token-file token.txt --tls-cert srv.pem --tls-key srv.key
cargo run --release -p wisedb-cli -- --addr https://127.0.0.1:7878 --lang lang/test.lang.toml --ca-file ca.pem --token-file token.txt
```
Cluster mein Raft **alag peer port** par chalta hai (`--peer-addr`), client port par nahi. Peer port par mTLS: `--peer-tls-cert/--peer-tls-key/--peer-tls-ca` (dono taraf certificate; mTLS ho to token nahi chahiye). mTLS na ho to peer port par shared token chahiye (ya loopback/`--insecure`). Membership badalne wale language commands ke liye alag `--admin-token-file` (header `x-admin-token`); bina uske `PERMISSION_DENIED`. Dekho decision 0027.

**Abhi nahi (limits):**
- Ek hi shared token: user/role/permissions nahi; jiske paas token hai wo sab kuch kar sakta hai.
- mTLS nahi (server client certificate nahi maangta); pehchaan token se.
- Raft RPC abhi bhi client wale port par hai (token se protected, par alag port/firewall rule nahi).
- Token rotate karne ke liye restart; revoke/expiry nahi.

## Session ids (Day 33)
- `OpenSession` RPC server ke OS RNG se **128-bit random id** (32 hex chars) deta hai. Client apna id nahi chun sakta; non-empty id jo table mein nahi (galat, expire, server restart, doosra node) -> `NOT_FOUND`, naya session **nahi** banta. Khaali `session_id` = one-shot statement (koi khuli transaction nahi).
- **Cluster mein session sirf usi node par rehta hai jahan `OpenSession` hua** (transaction ka buffer usi node ki memory mein hai). Leader badle ya client redirect ho to naya `OpenSession` karna padta hai aur purani khuli transaction rollback maani jaati hai. CLI ye khud karta hai aur batata hai.

## Request limits aur shutdown (Day 33)
Flags: `--request-timeout-secs` (30), `--max-result-rows` (100000), `--max-inflight` (256), `--drain-secs` (10). Limit par `RESOURCE_EXHAUSTED`/`DEADLINE_EXCEEDED`/error code `TIMEOUT`, kabhi chupchap kaatna nahi. SIGTERM/Ctrl+C par drain: naye requests `UNAVAILABLE`, chalte hue poore hone do, phir Raft shutdown, storage flush. Raft fail-stop par bhi wahi raasta aur process non-zero code se nikalta hai.
