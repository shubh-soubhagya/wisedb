# gRPC server aur CLI

## Contract (`proto/wisedb.proto`)
Ek hi RPC: `Execute(ExecuteRequest{session_id, text, consistency}) -> ExecuteResponse{results[], error}`. Client **sirf text** bhejta hai; parse server par hota hai (language file server ke paas). (Plan ka `Raft` RPC Day 24 mein judega.)

- `ResultSet` = `kind` (OK/AFFECTED/ROWS/SCORED/VALUE) + columns + rows (`Value` oneof: null/bool/int/float/text/bytes/json/vector; `distance` sirf SCORED mein).
- Poora text pehle parse hota hai: syntax galti ho to **kuch bhi nahi chalta**. Runtime galti par ruk jaata hai: `results` mein ab tak ke nateeje, `error` mein wajah.
- `session_id` khaali = ek-baar ka session (sirf auto-commit). Wahi id = wahi session, to `Begin` ... `Commit` kai calls mein chal sakta hai. Alag id = alag transaction (isolation).
- `consistency` DEFAULT = session ka level. STRONG/EVENTUAL us call se pehle session par set hota hai (nateeje mein nahi dikhta). Asar Day 26 se.

## Server (`wisedb-server`)
`wisedb-server --data <dir> [--addr 127.0.0.1:7878] [--lang lang/wisedb.lang.toml]`. Executor sync aur blocking hai, isliye har request `tokio::task::spawn_blocking` mein chalti hai. Har session ka apna `Mutex<Session>`: ek session ke do requests aapas mein serial, alag sessions parallel. `protoc` install nahi chahiye (`protoc-bin-vendored` build.rs mein).
Jab tak `lang/wisedb.lang.toml` ke `{{...}}` nahi bhare, server saaf error ke saath start hi nahi hota.

## CLI (`wisedb-cli`)
`wisedb-cli [--addr http://127.0.0.1:7878] [--lang <file>] [-f script]`. rustyline REPL: statement poora (language ka `statement_end`) hone tak multi-line (`Language::is_complete`: lex karke aakhri token dekhta hai, to quote ke andar `;` ant nahi maana jaata). Nateeja ASCII table mein. `exit`/Ctrl-D se bahar, Ctrl-C adhura statement hataata hai. `-f` ya piped stdin = bina prompt ke script.

## Jo nahi hai
TLS/auth, session ka timeout (sessions memory mein rehte hain jab tak server chale), streaming results (poora nateeja ek response mein), `Raft` RPC (Day 24).
