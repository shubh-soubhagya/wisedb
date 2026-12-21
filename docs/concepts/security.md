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
Cluster mein har node par `--auth-token-file`, `--tls-cert/--tls-key` aur `--tls-ca` (peers ko verify karne ke liye).

**Abhi nahi (limits):**
- Ek hi shared token: user/role/permissions nahi; jiske paas token hai wo sab kuch kar sakta hai.
- mTLS nahi (server client certificate nahi maangta); pehchaan token se.
- Raft RPC abhi bhi client wale port par hai (token se protected, par alag port/firewall rule nahi).
- `session_id` abhi bhi client banata hai (token wala client doosre ka session guess kar sakta hai).
- Token rotate karne ke liye restart; revoke/expiry nahi.
