//! `wisedb-cli [--addr http://127.0.0.1:7878] [--lang <file.lang.toml>] [-f script.txt]`
//!
//! REPL: statement `;` (ya language ka `statement_end`) tak multi-line likho. Language file sirf ye jaanne ke liye
//! padhi jaati hai ki statement kab poora hua; parse server karta hai. `-f` ya piped stdin: bina prompt ke chalata hai.

use std::io::{IsTerminal, Read};

use rustyline::error::ReadlineError;
use rustyline::DefaultEditor;
use wisedb_lang::Language;
use wisedb_server::pb::value::Kind;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{
    result_set::Kind as K, ErrorCode, ExecuteRequest, ExecuteResponse, OpenSessionRequest,
    ResultSet, Value,
};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

// Ek cell ka text.
fn cell(v: &Value) -> String {
    match &v.kind {
        None | Some(Kind::Null(_)) => "null".into(),
        Some(Kind::Boolean(b)) => b.to_string(),
        Some(Kind::Int(i)) => i.to_string(),
        Some(Kind::Float(f)) => f.to_string(),
        Some(Kind::Text(s)) => s.clone(),
        Some(Kind::Data(b)) => format!(
            "0x{}",
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        ),
        Some(Kind::Json(j)) => j.clone(),
        Some(Kind::Vector(v)) => format!("{:?}", v.values),
    }
}

/// Rows ko seedhi-lakeer table mein (har column apni sabse lambi cell jitna chaura).
fn table(cols: &[String], rows: &[Vec<String>]) -> String {
    let mut w: Vec<usize> = cols.iter().map(|c| c.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    let line = |cells: &[String]| {
        let parts: Vec<String> = cells
            .iter()
            .zip(&w)
            .map(|(c, w)| format!("{c:<w$}"))
            .collect();
        format!("| {} |", parts.join(" | "))
    };
    let sep = format!(
        "+-{}-+",
        w.iter()
            .map(|w| "-".repeat(*w))
            .collect::<Vec<_>>()
            .join("-+-")
    );
    let mut out = vec![sep.clone(), line(cols), sep.clone()];
    out.extend(rows.iter().map(|r| line(r)));
    out.push(sep);
    out.join("\n")
}

fn show(r: &ResultSet) -> String {
    match K::try_from(r.kind).unwrap_or(K::Ok) {
        K::Ok => "OK".into(),
        K::Affected => format!("{} row(s) affected", r.affected),
        K::Value if r.has_value => String::from_utf8_lossy(&r.value).into_owned(),
        K::Value => "(none)".into(),
        kind => {
            let scored = kind == K::Scored;
            let mut cols = r.columns.clone();
            if scored {
                cols.push("distance".into());
            }
            let rows: Vec<Vec<String>> = r
                .rows
                .iter()
                .map(|row| {
                    let mut c: Vec<String> = row.values.iter().map(cell).collect();
                    if scored {
                        c.push(format!("{:.4}", row.distance.unwrap_or(f32::NAN)));
                    }
                    c
                })
                .collect();
            format!("{}\n({} row(s))", table(&cols, &rows), rows.len())
        }
    }
}

fn print_response(resp: &ExecuteResponse) {
    for r in &resp.results {
        println!("{}", show(r));
    }
    if !resp.error.is_empty() {
        eprintln!("error: {}", resp.error);
        // Error code ke hisaab se agla kadam batao (string parse nahi karte).
        if let Some(h) = code_hint(resp.code) {
            eprintln!("{h}");
        }
    }
}

// Error code par user ko kya karna chahiye (None = koi khaas salah nahi).
fn code_hint(code: i32) -> Option<&'static str> {
    match ErrorCode::try_from(code).unwrap_or(ErrorCode::Internal) {
        ErrorCode::Conflict => Some("(conflict: kisi aur transaction se takrao, dobara try karo)"),
        ErrorCode::Timeout => {
            Some("(timeout: nateeja pata nahi, pehle check karo ki likha gaya ya nahi)")
        }
        ErrorCode::ResourceExhausted => {
            Some("(server vyast ya limit paar: thodi der baad try karo)")
        }
        ErrorCode::Unavailable => {
            Some("(server abhi nahi de sakta: baad mein ya doosre node se try karo)")
        }
        ErrorCode::NotFound => Some("(session/cheez nahi mili)"),
        ErrorCode::PermissionDenied => Some(
            "(admin command ke liye CLI ko --admin-token-file do aur server par bhi wahi token)",
        ),
        ErrorCode::Ok | ErrorCode::Invalid | ErrorCode::NotLeader | ErrorCode::Internal => None,
    }
}

// Server se judi connection. `leader_addr` aaye (follower ne mana kiya) to leader se judkar wahi text dobara bhejta hai,
// par sirf jab kuch chala hi nahi tha (warna adha script do baar chal jaata).
struct Conn {
    client: WiseDbClient<tonic::transport::Channel>,
    session_id: String,
    // Server ka token (`--token-file`), har request par jaata hai.
    token: Option<std::sync::Arc<str>>,
    // `--admin-token-file`: admin commands (node jodo/hatao) ke liye `x-admin-token` header.
    admin_token: Option<std::sync::Arc<str>>,
    // `--ca-file` ho to `https://` connections is CA se verify hote hain.
    tls: Option<tonic::transport::ClientTlsConfig>,
}

// Server se judo (TLS config ho to uske saath).
async fn connect(
    addr: &str,
    tls: &Option<tonic::transport::ClientTlsConfig>,
) -> Result<WiseDbClient<tonic::transport::Channel>, String> {
    let mut ep =
        tonic::transport::Endpoint::from_shared(addr.to_string()).map_err(|e| e.to_string())?;
    if let Some(t) = tls {
        ep = ep.tls_config(t.clone()).map_err(|e| e.to_string())?;
    }
    let ch = ep.connect().await.map_err(|e| e.to_string())?;
    Ok(WiseDbClient::new(ch))
}

impl Conn {
    // Server se naya session (id server banata hai). Session usi node par rehta hai jis se OpenSession hua.
    async fn open_session(&mut self) -> Result<(), String> {
        let mut request = tonic::Request::new(OpenSessionRequest {});
        wisedb_server::auth::attach(&mut request, self.token.as_deref())?;
        self.session_id = self
            .client
            .open_session(request)
            .await
            .map_err(|e| format!("session nahi khula: {}", e.message()))?
            .into_inner()
            .session_id;
        Ok(())
    }

    async fn send(&mut self, text: String) -> Result<ExecuteResponse, String> {
        let mut redirects = 0;
        loop {
            let req = ExecuteRequest {
                session_id: self.session_id.clone(),
                text: text.clone(),
                consistency: 0,
            };
            let mut request = tonic::Request::new(req);
            wisedb_server::auth::attach(&mut request, self.token.as_deref())?;
            wisedb_server::auth::attach_admin(&mut request, self.admin_token.as_deref())?;
            let resp = self.client.execute(request).await;
            let resp = match resp {
                Ok(r) => r.into_inner(),
                // Session server par nahi mila (expire/restart/doosra node): naya session lo, par purani transaction gayi.
                Err(st) if st.code() == tonic::Code::NotFound => {
                    self.open_session().await?;
                    return Err(
                        "session expire ho gaya ya server restart hua; khuli transaction rollback maani jaaye. Naya session khol diya, statement dobara bhejo"
                            .into(),
                    );
                }
                Err(st) => return Err(st.message().to_string()),
            };
            if !resp.leader_addr.is_empty() && resp.results.is_empty() && redirects < 3 {
                redirects += 1;
                eprintln!("(leader {} par dobara bhej raha hoon)", resp.leader_addr);
                self.client = connect(&resp.leader_addr, &self.tls)
                    .await
                    .map_err(|e| format!("leader {} se connect nahi hua: {e}", resp.leader_addr))?;
                // Session node-local hai: leader par naya session chahiye (pichla follower par reh gaya). Redirect tab
                // hi hota hai jab kuch chala nahi, isliye koi adhura kaam nahi khota; khuli transaction (agar thi) follower par
                // thi, wo ab yahan nahi hai: batao.
                self.open_session().await?;
                eprintln!("(leader par naya session; pichli khuli transaction, agar thi, rollback maani jaaye)");
                continue;
            }
            return Ok(resp);
        }
    }
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let addr = arg(&args, "--addr").unwrap_or_else(|| "http://127.0.0.1:7878".into());
    let lang_path = arg(&args, "--lang").unwrap_or_else(|| "lang/wisedb.lang.toml".into());
    let text = std::fs::read_to_string(&lang_path).map_err(|e| format!("{lang_path}: {e}"))?;
    let lang = Language::from_toml(&text).map_err(|e| format!("{lang_path}: {e}"))?;
    let tls = match arg(&args, "--ca-file") {
        Some(p) => Some(wisedb_server::tls::client_config(std::path::Path::new(&p))?),
        None => None,
    };
    let client = connect(&addr, &tls)
        .await
        .map_err(|e| format!("{addr} se connect nahi hua: {e}"))?;
    let token = match arg(&args, "--token-file") {
        Some(p) => Some(wisedb_server::auth::read_token_file(std::path::Path::new(
            &p,
        ))?),
        None => None,
    };
    let admin_token = match arg(&args, "--admin-token-file") {
        Some(p) => Some(wisedb_server::auth::read_token_file(std::path::Path::new(
            &p,
        ))?),
        None => None,
    };
    let mut conn = Conn {
        client,
        // Session id server deta hai (neeche open_session); client apna id nahi chunta.
        session_id: String::new(),
        token,
        admin_token,
        tls,
    };
    // Har CLI ka apna session: Begin/Commit isi connection ke statements par chalte hain.
    conn.open_session().await?;

    // Script mode: -f file, ya stdin pipe.
    let script = match arg(&args, "-f") {
        Some(p) => Some(std::fs::read_to_string(&p).map_err(|e| format!("{p}: {e}"))?),
        None if !std::io::stdin().is_terminal() => {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .map_err(|e| e.to_string())?;
            Some(s)
        }
        None => None,
    };
    if let Some(script) = script {
        let resp = conn.send(script).await?;
        print_response(&resp);
        return if resp.error.is_empty() {
            Ok(())
        } else {
            Err("script fail hui".into())
        };
    }

    let mut rl = DefaultEditor::new().map_err(|e| e.to_string())?;
    let mut buf = String::new();
    loop {
        let prompt = if buf.is_empty() {
            "wisedb> "
        } else {
            "   ...> "
        };
        match rl.readline(prompt) {
            Ok(line) => {
                if buf.is_empty() && matches!(line.trim(), "exit" | "quit" | "\\q") {
                    break;
                }
                if buf.is_empty() && line.trim().is_empty() {
                    continue;
                }
                let _ = rl.add_history_entry(line.as_str());
                buf.push_str(&line);
                buf.push('\n');
                // Statement poora hua to bhejo, nahi to agli line ka intezaar.
                if lang.is_complete(&buf) {
                    match conn.send(std::mem::take(&mut buf)).await {
                        Ok(resp) => print_response(&resp),
                        Err(e) => eprintln!("rpc error: {e}"),
                    }
                }
            }
            // Ctrl-C: adhura statement chhodo. Ctrl-D: bahar.
            Err(ReadlineError::Interrupted) => buf.clear(),
            Err(ReadlineError::Eof) => break,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // CONFLICT par "dobara try karo" salah, aur jin codes par salah nahi wo None.
    #[test]
    fn hints_follow_error_code() {
        let h = code_hint(ErrorCode::Conflict as i32).unwrap();
        assert!(h.contains("dobara try karo"));
        assert!(code_hint(ErrorCode::Ok as i32).is_none());
        assert!(code_hint(ErrorCode::NotLeader as i32).is_none());
        assert!(code_hint(ErrorCode::Timeout as i32).is_some());
    }
}
