//! `wisedb-cli [--addr http://127.0.0.1:7878] [--lang <file.lang.toml>] [-f script.txt]` `[--param kism:value]...`
//!
//! REPL: statement `;` (ya language ka `statement_end`) tak multi-line likho. Language file sirf ye jaanne ke liye
//! padhi jaati hai ki statement kab poora hua; parse server karta hai. `-f` ya piped stdin: bina prompt ke chalata hai.

use std::io::{IsTerminal, Read};

use rustyline::error::ReadlineError;
use rustyline::DefaultEditor;
use wisedb_lang::Language;
use wisedb_model::Datum;
use wisedb_server::convert::datum_to_pb;
use wisedb_server::pb::value::Kind;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{
    result_set::Kind as K, ErrorCode, ExecuteRequest, OpenSessionRequest, ResultChunk, ResultSet,
    Value,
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

// Error ko aur (agar ho to) uski salah ko stderr par.
fn print_error(msg: &str, code: i32) {
    eprintln!("error: {msg}");
    // Error code ke hisaab se agla kadam batao (string parse nahi karte).
    if let Some(h) = code_hint(code) {
        eprintln!("{h}");
    }
}

// Ek stream ke chunks ko screen par laata hai. Chhota nateeja (ek hi chunk mein poora) pehle jaisa seedhi-lakeer table
// hota hai. Bada nateeja chunk aate hi chhapta hai: pehle chunk se column chaudai tay hoti hai, aage ki rows usi chaudai
// mein (lambi cell bas bahar nikal jaati hai), aur ant mein ginti. Poori table RAM mein nahi rakhte.
#[derive(Default)]
struct Printer {
    // Abhi kaun sa statement chhap rahe hain.
    statement: Option<u32>,
    cols: Vec<String>,
    widths: Vec<usize>,
    // Header chhap chuke (bada nateeja)?
    streaming: bool,
    count: usize,
    // Kuch bhi chhapa gaya (redirect sirf tab jab kuch nahi chhapa)?
    printed: bool,
}

// Column-chaudai ki seema (pehle chunk se): ek bahut lambi cell poori table ko chauda na kar de.
const MAX_COL_WIDTH: usize = 60;

fn row_line(cells: &[String], w: &[usize]) -> String {
    let parts: Vec<String> = cells
        .iter()
        .zip(w)
        .map(|(c, w)| format!("{c:<w$}"))
        .collect();
    format!("| {} |", parts.join(" | "))
}

fn rule(w: &[usize]) -> String {
    format!(
        "+-{}-+",
        w.iter()
            .map(|w| "-".repeat(*w))
            .collect::<Vec<_>>()
            .join("-+-")
    )
}

impl Printer {
    // Ek chunk chhapo. Galti wale chunk ko caller sambhalta hai.
    fn chunk(&mut self, c: &ResultChunk) {
        let Some(r) = &c.result else { return };
        self.printed = true;
        if K::try_from(r.kind).unwrap_or(K::Ok) != K::Rows {
            println!("{}", show(r));
            return;
        }
        // Naya statement: ginti aur header reset.
        if self.statement != Some(c.statement) {
            *self = Printer {
                statement: Some(c.statement),
                printed: true,
                ..Printer::default()
            };
        }
        if !r.columns.is_empty() {
            self.cols = r.columns.clone();
        }
        let rows: Vec<Vec<String>> = r
            .rows
            .iter()
            .map(|row| row.values.iter().map(cell).collect())
            .collect();
        self.count += rows.len();
        // Poora nateeja ek hi chunk mein: purana aligned table.
        if !self.streaming && c.end_of_statement {
            println!("{}\n({} row(s))", table(&self.cols, &rows), rows.len());
            return;
        }
        if !self.streaming {
            self.widths = self
                .cols
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    rows.iter()
                        .filter_map(|r| r.get(i))
                        .map(|c| c.chars().count())
                        .chain([name.chars().count()])
                        .max()
                        .unwrap_or(0)
                        .min(MAX_COL_WIDTH)
                })
                .collect();
            println!("{}", rule(&self.widths));
            println!("{}", row_line(&self.cols, &self.widths));
            println!("{}", rule(&self.widths));
            self.streaming = true;
        }
        for row in &rows {
            println!("{}", row_line(row, &self.widths));
        }
        if c.end_of_statement {
            println!("{}\n({} row(s))", rule(&self.widths), self.count);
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
        ErrorCode::Busy => Some("(server BUSY: thodi der baad ya doosre node se try karo)"),
        ErrorCode::Ok | ErrorCode::Invalid | ErrorCode::NotLeader | ErrorCode::Internal => None,
    }
}

// BUSY par kitni baar dobara bhejein.
const BUSY_RETRIES: u32 = 5;

// Server ne BUSY diya ho to kitni der rukein: uska `retry-after-ms`, har koshish par dugna (adhiktam 2 s). `None` = BUSY nahi.
fn busy_backoff(status: &tonic::Status, attempt: u32) -> Option<std::time::Duration> {
    let meta = |k: &str| status.metadata().get(k)?.to_str().ok()?.parse::<u64>().ok();
    if meta("wisedb-code") != Some(ErrorCode::Busy as u64) {
        return None;
    }
    let base = meta("retry-after-ms").unwrap_or(50);
    let ms = base.saturating_mul(1 << attempt.min(6)).min(2_000);
    Some(std::time::Duration::from_millis(ms))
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
    // `--param`: script ke param markers ki values (binary jaati hain, text mein nahi judti).
    params: Vec<Value>,
}

// `--param` ki value: `kism:value`. Kism likhna zaroori hai, taaki "5" number hai ya text ye andaaza na lagana pade.
fn parse_param(s: &str) -> Result<Value, String> {
    let (kind, v) = s
        .split_once(':')
        .ok_or_else(|| format!("--param `{s}`: `kism:value` chahiye"))?;
    let bad = |e: String| format!("--param `{s}`: {e}");
    let datum = match kind {
        "int" => Datum::Int(v.parse().map_err(|_| bad("poora number nahi".into()))?),
        "float" => Datum::Float(v.parse().map_err(|_| bad("number nahi".into()))?),
        "bool" => Datum::Bool(v.parse().map_err(|_| bad("true ya false".into()))?),
        "text" => Datum::Text(v.to_string()),
        "null" => Datum::Null,
        "json" => Datum::Json(serde_json::from_str(v).map_err(|e| bad(e.to_string()))?),
        "vector" => Datum::Vector(
            v.split(',')
                .map(|x| x.trim().parse::<f32>())
                .collect::<Result<_, _>>()
                .map_err(|_| bad("comma se alag numbers chahiye".into()))?,
        ),
        _ => return Err(bad("kism int|float|bool|text|null|json|vector".into())),
    };
    Ok(datum_to_pb(&datum))
}

// Saare `--param`, likhe gaye order mein.
fn params_from(args: &[String]) -> Result<Vec<Value>, String> {
    args.windows(2)
        .filter(|w| w[0] == "--param")
        .map(|w| parse_param(&w[1]))
        .collect()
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

    // Script ko ExecuteStream se chalao aur nateeja aate hi chhapo. `Ok(true)` = sab theek, `Ok(false)` = server ne galti
    // batayi (chhapi ja chuki). `leader_addr` aaye (follower ne mana kiya) to leader se judkar wahi text dobara bhejta hai,
    // par sirf jab kuch chhapa hi nahi tha (warna adha script do baar chal jaata).
    async fn send(&mut self, text: String) -> Result<bool, String> {
        let mut redirects = 0;
        let mut busy = 0;
        'again: loop {
            let req = ExecuteRequest {
                session_id: self.session_id.clone(),
                text: text.clone(),
                consistency: 0,
                params: self.params.clone(),
                ..Default::default()
            };
            let mut request = tonic::Request::new(req);
            wisedb_server::auth::attach(&mut request, self.token.as_deref())?;
            wisedb_server::auth::attach_admin(&mut request, self.admin_token.as_deref())?;
            let mut stream = match self.client.execute_stream(request).await {
                Ok(r) => r.into_inner(),
                // Session server par nahi mila (expire/restart/doosra node): naya session lo, par purani transaction gayi.
                Err(st) if st.code() == tonic::Code::NotFound => {
                    self.open_session().await?;
                    return Err(
                        "session expire ho gaya ya server restart hua; khuli transaction rollback maani jaaye. Naya session khol diya, statement dobara bhejo"
                            .into(),
                    );
                }
                // BUSY = request chali hi nahi, isliye dobara bhejna safe hai (write bhi).
                Err(st) => match busy_backoff(&st, busy) {
                    Some(wait) if busy < BUSY_RETRIES => {
                        busy += 1;
                        tokio::time::sleep(wait).await;
                        continue 'again;
                    }
                    _ => return Err(st.message().to_string()),
                },
            };
            let mut printer = Printer::default();
            let mut finished = false;
            loop {
                let chunk = match stream.message().await {
                    Ok(Some(c)) => c,
                    Ok(None) => break,
                    Err(st) => return Err(st.message().to_string()),
                };
                if !chunk.error.is_empty() {
                    if !chunk.leader_addr.is_empty() && !printer.printed && redirects < 3 {
                        redirects += 1;
                        eprintln!("(leader {} par dobara bhej raha hoon)", chunk.leader_addr);
                        self.client =
                            connect(&chunk.leader_addr, &self.tls).await.map_err(|e| {
                                format!("leader {} se connect nahi hua: {e}", chunk.leader_addr)
                            })?;
                        // Session node-local hai: leader par naya session chahiye. Redirect tab hi hota hai jab kuch
                        // chala nahi, isliye koi adhura kaam nahi khota; khuli transaction (agar thi) follower par thi.
                        self.open_session().await?;
                        eprintln!("(leader par naya session; pichli khuli transaction, agar thi, rollback maani jaaye)");
                        continue 'again;
                    }
                    print_error(&chunk.error, chunk.code);
                    return Ok(false);
                }
                printer.chunk(&chunk);
                finished |= chunk.end_of_stream;
            }
            // Server ne na error bheji na "poora hua": stream beech mein toota (dheema client chhoda gaya ya connection).
            if !finished {
                return Err("stream beech mein toot gaya: nateeja adhura ho sakta hai".into());
            }
            return Ok(true);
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
        params: params_from(&args)?,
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
        return if conn.send(script).await? {
            Ok(())
        } else {
            Err("script fail hui".into())
        };
    }

    // REPL mein har statement ke params alag hote; ek hi list sab par lagana galti hoti.
    if !conn.params.is_empty() {
        return Err("--param sirf script mode mein (-f ya stdin)".into());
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
                    if let Err(e) = conn.send(std::mem::take(&mut buf)).await {
                        eprintln!("rpc error: {e}");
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

    // BUSY par hi backoff, server ke `retry-after-ms` se shuru, badhta hua par 2 s se upar nahi.
    #[test]
    fn busy_backoff_uses_the_server_hint() {
        let mut st = tonic::Status::resource_exhausted("x");
        assert!(
            busy_backoff(&st, 0).is_none(),
            "row limit wala error BUSY nahi"
        );
        st.metadata_mut()
            .insert("wisedb-code", (ErrorCode::Busy as i32).into());
        st.metadata_mut().insert("retry-after-ms", 100.into());
        let ms = |a| busy_backoff(&st, a).map(|d| d.as_millis());
        assert_eq!((ms(0), ms(1), ms(20)), (Some(100), Some(200), Some(2000)));
    }

    // `--param` kism ke saath padha jaata hai; hostile text bhi sirf text.
    #[test]
    fn params_are_typed_and_keep_their_order() {
        let args: Vec<String> = [
            "-f",
            "x",
            "--param",
            "text:a:'; drop",
            "--param",
            "int:-5",
            "--param",
            "vector:1, 2.5",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let got: Vec<Datum> = params_from(&args)
            .unwrap()
            .iter()
            .map(wisedb_server::convert::datum_from_pb)
            .collect();
        assert_eq!(
            got,
            vec![
                Datum::Text("a:'; drop".into()),
                Datum::Int(-5),
                Datum::Vector(vec![1.0, 2.5])
            ]
        );
        for bad in ["5", "int:x", "vector:", "json:{", "blob:1"] {
            assert!(parse_param(bad).is_err(), "{bad}");
        }
    }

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
