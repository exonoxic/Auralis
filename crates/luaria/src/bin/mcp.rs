//! Servidor MCP (Model Context Protocol, JSON-RPC 2.0 sobre stdio) do Auralis.
//!
//! Expõe o motor como ferramentas para um agente: status do cliente, execução
//! de Luau no jogo ao vivo, scripts do Auralis, workspace e log do cliente.

use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use luaria::engine::{ErroMotor, Motor};
use luaria::process::candidatos_payload;

const PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_LOG_LINES: usize = 500;
const MAX_SCRIPT_BYTES: usize = 192 * 1024 * 1024;

static MOTOR: OnceLock<Mutex<Option<Motor>>> = OnceLock::new();

fn motor_slot() -> &'static Mutex<Option<Motor>> {
    MOTOR.get_or_init(|| Mutex::new(None))
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
}

fn scripts_dir() -> PathBuf {
    home().join(".local/share/luaria/scripts")
}

fn workspace_dir() -> PathBuf {
    home().join(".config/luaria/Workspace")
}

/// Resolve um nome relativo dentro de `base` sem permitir sair dela.
fn resolver_relativo(base: &Path, nome: &str) -> Result<PathBuf, String> {
    let nome = nome.trim();
    if nome.is_empty() {
        return Err("empty path".into());
    }
    if nome.contains('\0') {
        return Err("invalid path".into());
    }
    let p = Path::new(nome);
    if p.is_absolute() {
        return Err("absolute paths are not allowed".into());
    }
    if p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err("path must be relative without .. or root".into());
    }
    Ok(base.join(p))
}

/// Log interno do cliente Roblox (Nightcap ou Mocktail) mais recente.
fn caminho_log_cliente() -> Option<PathBuf> {
    // Prefer Nightcap's session log: both the session log and appData's _last.log are
    // appended at the same time, so sorting them together by mtime can flip between
    // two files mid-session and make offset tracking read a huge log from the start.
    let mut sess: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for base in [
        home().join(".var/app/io.github.CoderDayton.nightcap"),
        home().join(".var/app/space.bigrat.mocktail"),
        home().join(".var/app/io.github.CoderDayton.nightcap-test"),
    ] {
        let logs = base.join(".local/state/mocktail/logs/sessions");
        if let Ok(dir) = fs::read_dir(&logs) {
            for e in dir.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "log") {
                    if let Ok(meta) = fs::metadata(&p) {
                        if meta.len() > 0 {
                            if let Ok(t) = meta.modified() {
                                sess.push((t, p));
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some((_, p)) = sess.into_iter().max_by_key(|(t, _)| *t) {
        return Some(p);
    }
    let mut candidatos = vec![PathBuf::from("/tmp/luaria-client.log")];
    for base in [
        home().join(".var/app/io.github.CoderDayton.nightcap"),
        home().join(".var/app/space.bigrat.mocktail"),
        home().join(".var/app/io.github.CoderDayton.nightcap-test"),
    ] {
        let logs = base.join(".local/state/mocktail/logs");
        candidatos.push(logs.join("latest.log"));
        let appdata = base.join("data/mocktail/android/data/files/appData/logs");
        if let Ok(dir) = fs::read_dir(appdata) {
            candidatos.extend(
                dir.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "log")),
            );
        }
    }
    candidatos
        .into_iter()
        .filter_map(|p| {
            let meta = fs::metadata(&p).ok()?;
            if meta.len() == 0 {
                return None;
            }
            Some((meta.modified().ok()?, p))
        })
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p)
}

fn tamanho_log(p: &Path) -> u64 {
    fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

fn linhas_do_log(p: &Path, desde: u64) -> Vec<String> {
    let Ok(bytes) = fs::read(p) else { return Vec::new() };
    // Never scan more than the tail of a huge log; scripts can write multi-MB base64 chunks.
    let tail = 512 * 1024usize;
    let inicio = if desde > 0 && desde as usize <= bytes.len() {
        (desde as usize).max(bytes.len().saturating_sub(tail))
    } else {
        bytes.len().saturating_sub(tail)
    };
    String::from_utf8_lossy(&bytes[inicio..])
        .lines()
        .map(|s| s.to_string())
        .collect()
}

/// Extrai as linhas de saída do Roblox (`[FLog::CreatorOutput]`) e erros.
fn extrair_saida(linhas: &[String]) -> Vec<String> {
    const MAX_LINE: usize = 2000;
    const MAX_TOTAL: usize = 96 * 1024;
    let mut out = Vec::new();
    let mut total = 0usize;
    for l in linhas {
        let Some(pos) = l.find("[FLog::CreatorOutput] ") else { continue };
        let texto = l[pos + "[FLog::CreatorOutput] ".len()..].trim_end();
        if texto.is_empty() || texto.starts_with("LUARIA_FS ") {
            continue;
        }
        let linha = if texto.len() > MAX_LINE {
            format!("{}… [{} chars truncated]", &texto[..texto.char_indices().map(|(i,_)| i).take_while(|i| *i <= MAX_LINE).last().unwrap_or(0)], texto.len())
        } else {
            texto.to_string()
        };
        if total + linha.len() > MAX_TOTAL {
            out.push(format!("… [output truncated after {} bytes]", total));
            break;
        }
        total += linha.len();
        out.push(linha);
    }
    out
}

fn conectar_motor(pid: Option<i32>) -> Result<std::sync::MutexGuard<'static, Option<Motor>>, String> {
    let mut guard = motor_slot().lock().map_err(|_| "motor lock poisoned".to_string())?;
    if let Some(pid) = pid {
        *guard = None;
        let m = Motor::conectar_pid(pid).map_err(|e| e.to_string())?;
        *guard = Some(m);
        return Ok(guard);
    }
    let precisa = match guard.as_ref() {
        None => true,
        Some(m) => {
            // O cliente pode ter fechado; revalidar é barato e reconecta.
            let ok = std::path::Path::new(&format!("/proc/{}", m.pid)).exists();
            !ok
        }
    };
    if precisa {
        *guard = Some(Motor::conectar().map_err(|e| e.to_string())?);
    }
    Ok(guard)
}

fn executar_codigo(codigo: &str, pid: Option<i32>, espera_ms: u64, verbose: bool) -> Result<String, String> {
    if codigo.len() > MAX_SCRIPT_BYTES {
        return Err("script too large".into());
    }
    let log_antes = caminho_log_cliente();
    let pos_antes = log_antes.as_deref().map(tamanho_log).unwrap_or(0);
    let mut guard = conectar_motor(pid)?;
    let motor = guard.as_mut().ok_or("no client".to_string())?;
    let mut passos = Vec::new();
    let resultado = motor.executar_com_log(codigo, &mut passos);
    drop(guard);

    if espera_ms > 0 {
        std::thread::sleep(Duration::from_millis(espera_ms.min(5000)));
    }

    // Lê o log do cliente a partir do ponto anterior; se o cliente trocou de
    // sessão/log, lê o log novo do começo.
    let log_depois = caminho_log_cliente();
    let mut saida = Vec::new();
    if let Some(p) = log_depois {
        let desde = if log_antes.as_deref() == Some(p.as_path()) { pos_antes } else { 0 };
        let linhas = linhas_do_log(&p, desde);
        saida = extrair_saida(&linhas);
    }

    let mut texto = String::new();
    match &resultado {
        Ok(()) => texto.push_str("ok\n"),
        Err(e) => texto.push_str(&format!("error: {e}\n")),
    }
    if !passos.is_empty() && (verbose || resultado.is_err()) {
        texto.push_str("\n[engine]\n");
        let mut total = 0usize;
        for l in passos {
            if total > 64 * 1024 {
                texto.push_str("… [engine log truncated]\n");
                break;
            }
            total += l.len() + 1;
            texto.push_str(&l);
            texto.push('\n');
        }
    }
    if !saida.is_empty() {
        texto.push_str("\n[output]\n");
        for l in saida {
            texto.push_str(&l);
            texto.push('\n');
        }
    } else if resultado.is_ok() {
        texto.push_str("\n[output]\n(no Roblox CreatorOutput lines)\n");
    }
    Ok(texto)
}

fn status_cliente() -> String {
    let clientes = candidatos_payload();
    let payload = luaria::payload_ativo();
    let mut out = String::new();
    if clientes.is_empty() {
        out.push_str("Roblox client: not open (no /proc/<pid> with libroblox.so mapped)\n");
    } else {
        for c in &clientes {
            out.push_str(&format!("Roblox client pid={} exec_size={:#x}\n", c.pid, c.tam_exec));
        }
    }
    if let Some(p) = payload {
        out.push_str(&format!("active payload: {}\n", p.display()));
        // current.json fica dois níveis acima de payloads/<id>/libroblox.so
        if let Some(raiz) = p.parent().and_then(|x| x.parent()).and_then(|x| x.parent()) {
            if let Ok(txt) = fs::read_to_string(raiz.join("current.json")) {
                if let Ok(j) = serde_json::from_str::<Value>(&txt) {
                    out.push_str(&format!(
                        "version: {} (code {})\n",
                        j.get("version_name").and_then(Value::as_str).unwrap_or("?"),
                        j.get("version_code").and_then(Value::as_i64).unwrap_or(0)
                    ));
                }
            }
        }
        match luaria::Elf::open(&p) {
            Ok(elf) => {
                let a = luaria::vm::resolve(&elf);
                out.push_str(&format!(
                    "anchors: luau_load={:?} luaD_call={:?} modern={}\n",
                    a.luau_load.map(|v| format!("{v:#x}")),
                    a.lua_d_call.map(|v| format!("{v:#x}")),
                    a.luau_load_moderno
                ));
            }
            Err(e) => out.push_str(&format!("payload read error: {e}\n")),
        }
    } else {
        out.push_str("active payload: none found\n");
    }
    match caminho_log_cliente() {
        Some(p) => out.push_str(&format!("client log: {}\n", p.display())),
        None => out.push_str("client log: none found\n"),
    }
    out
}

fn definicoes() -> Vec<Value> {
    vec![
        json!({
            "name": "status",
            "description": "Show the open Roblox client process, active payload version/anchors and client log path.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "execute",
            "description": "Run Luau code inside the Roblox experience currently open in Nightcap/Mocktail via Auralis. Returns execution diagnostics and Roblox print output.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": { "type": "string", "description": "Luau source code to execute in the game" },
                    "pid": { "type": "integer", "description": "Optional Roblox client pid (defaults to the active client)" },
                    "wait_ms": { "type": "integer", "description": "How long to wait for Roblox log output after execution (0-5000, default 350)" },
                    "verbose": { "type": "boolean", "description": "Include the full Auralis engine diagnostic log" }
                },
                "required": ["code"]
            }
        }),
        json!({
            "name": "run_script",
            "description": "Execute a saved Auralis script by name from ~/.local/share/luaria/scripts inside the Roblox client.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Relative script file name under the Auralis scripts folder" },
                    "pid": { "type": "integer" },
                    "wait_ms": { "type": "integer" }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "list_scripts",
            "description": "List saved scripts in the Auralis scripts folder.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "read_script",
            "description": "Read a saved Auralis script.",
            "inputSchema": {
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "required": ["name"]
            }
        }),
        json!({
            "name": "write_script",
            "description": "Create or overwrite a script in the Auralis scripts folder.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["name", "content"]
            }
        }),
        json!({
            "name": "client_logs",
            "description": "Read the most recent lines of the Roblox client log (optionally filtered by substring).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lines": { "type": "integer", "description": "Number of tail lines (default 100, max 500)" },
                    "filter": { "type": "string", "description": "Only include lines containing this text" }
                }
            }
        }),
        json!({
            "name": "list_workspace",
            "description": "List files in the Auralis workspace (~/.config/luaria/Workspace).",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "read_workspace",
            "description": "Read a file from the Auralis workspace.",
            "inputSchema": {
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "required": ["name"]
            }
        }),
        json!({
            "name": "write_workspace",
            "description": "Write a file to the Auralis workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["name", "content"]
            }
        }),
    ]
}

fn lista_arquivos(dir: &Path) -> Result<String, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut itens: Vec<_> = fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    itens.sort_by_key(|e| e.file_name());
    let mut out = String::new();
    for e in itens {
        let meta = e.metadata().ok();
        let tipo = if e.path().is_dir() { "dir " } else { "file" };
        out.push_str(&format!(
            "{tipo} {:>9} {}\n",
            meta.map(|m| m.len()).unwrap_or(0),
            e.file_name().to_string_lossy()
        ));
    }
    if out.is_empty() {
        out.push_str("(empty)\n");
    }
    Ok(out)
}

fn ler_arquivo(base: &Path, nome: &str) -> Result<String, String> {
    let p = resolver_relativo(base, nome)?;
    let bytes = fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    if bytes.len() > MAX_SCRIPT_BYTES {
        return Err("file too large".into());
    }
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

fn escrever_arquivo(base: &Path, nome: &str, conteudo: &str) -> Result<String, String> {
    let p = resolver_relativo(base, nome)?;
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&p, conteudo.as_bytes()).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(format!("wrote {} bytes to {}\n", conteudo.len(), p.display()))
}

fn tool_client_logs(args: &Value) -> Result<String, String> {
    let n = args.get("lines").and_then(Value::as_u64).unwrap_or(100).clamp(1, MAX_LOG_LINES as u64) as usize;
    let filtro = args.get("filter").and_then(Value::as_str).unwrap_or("").to_lowercase();
    let Some(p) = caminho_log_cliente() else {
        return Ok("no client log found".into());
    };
    let txt = fs::read_to_string(&p).map_err(|e| e.to_string())?;
    let mut linhas: Vec<&str> = txt
        .lines()
        .filter(|l| filtro.is_empty() || l.to_lowercase().contains(&filtro))
        .collect();
    if linhas.len() > n {
        linhas = linhas.split_off(linhas.len() - n);
    }
    Ok(format!("{}\n{}", p.display(), linhas.join("\n")))
}

fn chamar_ferramenta(nome: &str, args: &Value) -> Result<String, String> {
    match nome {
        "status" => Ok(status_cliente()),
        "execute" => {
            let code = args
                .get("code")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing 'code' string".to_string())?;
            let pid = args.get("pid").and_then(Value::as_i64).map(|v| v as i32);
            let wait = args.get("wait_ms").and_then(Value::as_u64).unwrap_or(350);
            let verbose = args.get("verbose").and_then(Value::as_bool).unwrap_or(false);
            executar_codigo(code, pid, wait, verbose)
        }
        "run_script" => {
            let nome = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing 'name' string".to_string())?;
            let codigo = ler_arquivo(&scripts_dir(), nome)?;
            let pid = args.get("pid").and_then(Value::as_i64).map(|v| v as i32);
            let wait = args.get("wait_ms").and_then(Value::as_u64).unwrap_or(350);
            let verbose = args.get("verbose").and_then(Value::as_bool).unwrap_or(false);
            executar_codigo(&codigo, pid, wait, verbose)
        }
        "list_scripts" => lista_arquivos(&scripts_dir()),
        "read_script" => {
            let nome = args.get("name").and_then(Value::as_str).ok_or("missing 'name'")?;
            ler_arquivo(&scripts_dir(), nome)
        }
        "write_script" => {
            let nome = args.get("name").and_then(Value::as_str).ok_or("missing 'name'")?;
            let conteudo = args.get("content").and_then(Value::as_str).ok_or("missing 'content'")?;
            escrever_arquivo(&scripts_dir(), nome, conteudo)
        }
        "client_logs" => tool_client_logs(args),
        "list_workspace" => lista_arquivos(&workspace_dir()),
        "read_workspace" => {
            let nome = args.get("name").and_then(Value::as_str).ok_or("missing 'name'")?;
            ler_arquivo(&workspace_dir(), nome)
        }
        "write_workspace" => {
            let nome = args.get("name").and_then(Value::as_str).ok_or("missing 'name'")?;
            let conteudo = args.get("content").and_then(Value::as_str).ok_or("missing 'content'")?;
            escrever_arquivo(&workspace_dir(), nome, conteudo)
        }
        outro => Err(format!("unknown tool: {outro}")),
    }
}

fn responder(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn erro(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

fn processar(req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications have no id and receive no response.
    let id = id?;

    match method {
        "initialize" => Some(responder(
            id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "luaria", "version": "1.0.0" },
                "instructions": "Auralis runs Luau in the Roblox Android client hosted by Nightcap/Mocktail on this machine. Use status to check the client, execute to run Luau code in the current experience, and client_logs to read Roblox output. Requires Roblox to be in an experience (not the menu)."
            }),
        )),
        "ping" => Some(responder(id, json!({}))),
        "tools/list" => Some(responder(id, json!({ "tools": definicoes() }))),
        "resources/list" => Some(responder(id, json!({ "resources": [] }))),
        "prompts/list" => Some(responder(id, json!({ "prompts": [] }))),
        "tools/call" => {
            let nome = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match chamar_ferramenta(nome, &args) {
                Ok(texto) => Some(responder(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": texto }],
                        "isError": false
                    }),
                )),
                Err(e) => Some(responder(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": e }],
                        "isError": true
                    }),
                )),
            }
        }
        _ => Some(erro(id, -32601, format!("method not found: {method}"))),
    }
}

fn main() {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut writer = stdout.lock();
    let mut linha = String::new();

    loop {
        linha.clear();
        match reader.read_line(&mut linha) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("[luaria-mcp] stdin error: {e}");
                break;
            }
        }
        let raw = linha.trim();
        if raw.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(e) => {
                let resp = erro(Value::Null, -32700, format!("parse error: {e}"));
                let _ = writeln!(writer, "{}", resp);
                let _ = writer.flush();
                continue;
            }
        };
        if let Some(resp) = processar(&req) {
            if writeln!(writer, "{}", resp).is_err() || writer.flush().is_err() {
                break;
            }
        }
    }
}
