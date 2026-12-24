//! Auto-update: GitHub Releases for installed binaries, or git pull + rebuild
//! for source checkouts. Checks run in the background; installing only happens
//! when the user confirms `Update & restart` in the UI.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value};

const REPO_PADRAO: &str = "exonoxic/Auralis";
const ASSET: &str = "auralis-linux-x86_64.tar.gz";
const CHECK_SECS: u64 = 6 * 3600;
const ESPERA_INICIAL: Duration = Duration::from_secs(4);

#[derive(Clone, Serialize)]
struct Estado {
    current: String,
    mode: String,
    repo: String,
    status: String,
    available: Option<String>,
    notes: Option<String>,
    url: Option<String>,
    message: Option<String>,
    checked_at: Option<u64>,
    source_dir: Option<String>,
}

impl Estado {
    fn inicial() -> Self {
        Self {
            current: env!("CARGO_PKG_VERSION").to_string(),
            mode: resolver_modo(),
            repo: repo_nome(),
            status: "idle".into(),
            available: None,
            notes: None,
            url: None,
            message: None,
            checked_at: None,
            source_dir: fonte_configurada().map(|p| p.display().to_string()),
        }
    }
}

static ESTADO: OnceLock<Mutex<Estado>> = OnceLock::new();
static OCUPADO: AtomicBool = AtomicBool::new(false);
static INICIADO: AtomicBool = AtomicBool::new(false);

fn estado() -> &'static Mutex<Estado> {
    ESTADO.get_or_init(|| Mutex::new(Estado::inicial()))
}

fn atualizar<F: FnOnce(&mut Estado)>(f: F) {
    if let Ok(mut e) = estado().lock() {
        f(&mut e);
    }
}

fn agora() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn truncar(texto: &str, max: usize) -> String {
    let mut s: String = texto.chars().take(max).collect();
    if texto.chars().count() > max {
        s.push('…');
    }
    s
}

fn env_trim(chave: &str) -> Option<String> {
    std::env::var(chave)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
}

fn cache_dir() -> PathBuf {
    env_trim("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".cache"))
        .join("auralis/updates")
}

fn bin_dir() -> PathBuf {
    env_trim("AURALIS_BIN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/bin"))
}

fn data_dir() -> PathBuf {
    env_trim("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/share"))
}

fn repo_nome() -> String {
    env_trim("AURALIS_UPDATE_REPO").unwrap_or_else(|| REPO_PADRAO.to_string())
}

fn api_base() -> String {
    env_trim("AURALIS_UPDATE_API")
        .unwrap_or_else(|| "https://api.github.com".into())
        .trim_end_matches('/')
        .to_string()
}

fn desligado() -> bool {
    matches!(
        env_trim("AURALIS_UPDATE_CHECK")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "0" | "false" | "off" | "no" | "disabled"
    )
}

fn comando_disponivel(nome: &str) -> bool {
    Command::new(nome)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn eh_fonte(dir: &Path) -> bool {
    dir.join("Cargo.toml").is_file()
        && dir.join("crates/luaria/Cargo.toml").is_file()
        && dir.join(".git").exists()
}

fn fonte_configurada() -> Option<PathBuf> {
    if let Some(v) = env_trim("AURALIS_SOURCE_DIR") {
        let p = PathBuf::from(v);
        return eh_fonte(&p).then_some(p);
    }
    if let Ok(cwd) = std::env::current_dir() {
        if eh_fonte(&cwd) {
            return Some(cwd);
        }
    }
    let p = home().join("Projects/Auralis");
    eh_fonte(&p).then_some(p)
}

fn git_remote(dir: &Path) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn resolver_modo() -> String {
    if desligado() {
        return "off".into();
    }
    if let Some(v) = env_trim("AURALIS_UPDATE_MODE") {
        match v.to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" => return "off".into(),
            "source" | "git" => return "source".into(),
            "release" | "releases" => return "release".into(),
            _ => {}
        }
    }
    if let Some(dir) = fonte_configurada() {
        if git_remote(&dir).is_some() && comando_disponivel("cargo") {
            return "source".into();
        }
    }
    "release".into()
}

/// Start the background check loop. Safe to call more than once.
pub fn iniciar() {
    if INICIADO.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("auralis-update".into())
        .spawn(|| {
            std::thread::sleep(ESPERA_INICIAL);
            loop {
                rodar_verificacao();
                std::thread::sleep(Duration::from_secs(CHECK_SECS));
            }
        });
}

pub fn status() -> Value {
    let e = estado().lock().unwrap().clone();
    serde_json::to_value(&e).unwrap_or_else(|_| json!({}))
}

/// Begins a background check. Returns immediately; poll `status()` for result.
pub fn solicitar_verificacao() {
    if desligado() || OCUPADO.load(Ordering::SeqCst) {
        return;
    }
    let pode = {
        let e = estado().lock().unwrap();
        e.status != "applying" && e.status != "downloading"
    };
    if !pode {
        return;
    }
    atualizar(|e| {
        if e.status != "ready" && e.status != "available" {
            e.status = "checking".into();
            e.message = None;
        }
    });
    let _ = std::thread::Builder::new()
        .name("auralis-update-check".into())
        .spawn(|| {
            rodar_verificacao();
        });
}

fn rodar_verificacao() {
    if OCUPADO.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Err(erro) = verificar() {
        let msg = truncar(&erro, 300);
        atualizar(|e| {
            if e.status == "ready" || e.status == "available" {
                e.message = Some(format!("Update check failed: {msg}"));
            } else {
                e.status = "error".into();
                e.message = Some(msg);
                e.checked_at = Some(agora());
            }
        });
    }
    OCUPADO.store(false, Ordering::SeqCst);
}

fn verificar() -> Result<(), String> {
    let modo = estado().lock().unwrap().mode.clone();
    match modo.as_str() {
        "off" => {
            atualizar(|e| {
                e.status = "off".into();
                e.message = Some("Automatic updates are disabled.".into());
            });
            Ok(())
        }
        "source" => verificar_fonte(),
        _ => verificar_release(),
    }
}

fn verificar_release() -> Result<(), String> {
    let repo = repo_nome();
    let api = format!("{}/repos/{}/releases/latest", api_base(), repo);
    let corpo = match curl_get(&api, true) {
        Ok(b) => b,
        Err(e) if e.contains("404") => {
            atualizar(|e| {
                e.current = env!("CARGO_PKG_VERSION").into();
                e.mode = "release".into();
                e.repo = repo;
                e.status = "up_to_date".into();
                e.available = None;
                e.notes = None;
                e.url = None;
                e.message = Some("No published releases yet.".into());
                e.checked_at = Some(agora());
            });
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let valor: Value = serde_json::from_slice(&corpo)
        .map_err(|e| format!("invalid GitHub release JSON: {e}"))?;
    let tag = valor["tag_name"].as_str().unwrap_or("").trim().to_string();
    if tag.is_empty() {
        return Err("latest release has no tag".into());
    }
    let notas = valor["body"]
        .as_str()
        .unwrap_or("")
        .trim()
        .chars()
        .take(1200)
        .collect::<String>();
    let html = valor["html_url"].as_str().unwrap_or("").to_string();
    let assets = valor["assets"].as_array().cloned().unwrap_or_default();
    let atual = env!("CARGO_PKG_VERSION").to_string();

    if !mais_nova(&tag, &atual) {
        atualizar(|e| {
            e.mode = "release".into();
            e.repo = repo;
            e.status = "up_to_date".into();
            e.available = None;
            e.notes = None;
            e.url = (!html.is_empty()).then_some(html);
            e.message = Some(format!("Auralis v{atual} is up to date."));
            e.checked_at = Some(agora());
        });
        return Ok(());
    }

    let url_asset = asset_url(&assets, ASSET)
        .ok_or_else(|| format!("release {tag} has no Linux build ({ASSET})"))?;
    let url_sums = asset_url(&assets, "SHA256SUMS")
        .ok_or_else(|| format!("release {tag} has no SHA256SUMS"))?;

    atualizar(|e| {
        e.mode = "release".into();
        e.repo = repo.clone();
        e.status = "downloading".into();
        e.available = Some(tag.clone());
        e.notes = (!notas.is_empty()).then_some(notas.clone());
        e.url = (!html.is_empty()).then_some(html.clone());
        e.message = Some(format!("Downloading Auralis {tag}…"));
        e.checked_at = Some(agora());
    });

    let dir = cache_dir().join(sanitizar_tag(&tag));
    fs::create_dir_all(&dir).map_err(|e| format!("create update cache: {e}"))?;
    let pronto = dir.join("ready");
    if !pronto.is_file() {
        let sums = curl_get(&url_sums, false)?;
        let texto = String::from_utf8_lossy(&sums);
        let esperado = parse_sha256sums(&texto, ASSET)
            .ok_or_else(|| format!("SHA256SUMS has no entry for {ASSET}"))?;
        let arquivo = dir.join(ASSET);
        baixar(&url_asset, &arquivo)?;
        let obtido = sha256_arquivo(&arquivo)?;
        if !obtido.eq_ignore_ascii_case(&esperado) {
            let _ = fs::remove_file(&arquivo);
            return Err(format!("checksum mismatch for {ASSET}"));
        }
        let extraido = dir.join("extract");
        if extraido.exists() {
            let _ = fs::remove_dir_all(&extraido);
        }
        fs::create_dir_all(&extraido).map_err(|e| format!("create extract dir: {e}"))?;
        extrair_tar(&arquivo, &extraido)?;
        if !extraido.join("auralis/bin/luaria").is_file() {
            return Err("release archive is missing auralis/bin/luaria".into());
        }
        fs::write(&pronto, tag.as_bytes()).map_err(|e| format!("mark update ready: {e}"))?;
        let _ = fs::remove_file(&arquivo);
    }

    atualizar(|e| {
        e.mode = "release".into();
        e.repo = repo;
        e.status = "ready".into();
        e.available = Some(tag.clone());
        e.notes = (!notas.is_empty()).then_some(notas);
        e.url = (!html.is_empty()).then_some(html);
        e.message = Some(format!("Auralis {tag} is ready — restart to update."));
        e.checked_at = Some(agora());
    });
    Ok(())
}

fn verificar_fonte() -> Result<(), String> {
    let dir = fonte_configurada()
        .ok_or_else(|| "source checkout not found (set AURALIS_SOURCE_DIR)".to_string())?;
    git_remote(&dir).ok_or_else(|| "source checkout has no origin remote".to_string())?;
    let repo = repo_nome();
    atualizar(|e| {
        e.mode = "source".into();
        e.repo = repo.clone();
        e.source_dir = Some(dir.display().to_string());
        e.url = Some(format!("https://github.com/{repo}"));
        e.checked_at = Some(agora());
    });

    let saida = Command::new("timeout")
        .args(["60", "git", "-C"])
        .arg(&dir)
        .args(["fetch", "--quiet", "--tags", "origin"])
        .output()
        .map_err(|e| format!("git fetch: {e}"))?;
    if !saida.status.success() {
        let erro = String::from_utf8_lossy(&saida.stderr).trim().to_string();
        return Err(if erro.is_empty() {
            "git fetch failed".into()
        } else {
            truncar(&erro, 260)
        });
    }

    let local = git_saida(&dir, &["rev-parse", "HEAD"])?;
    let remoto = git_saida(&dir, &["rev-parse", "origin/main"])
        .or_else(|_| git_saida(&dir, &["rev-parse", "origin/master"]))?;
    if local == remoto {
        atualizar(|e| {
            e.status = "up_to_date".into();
            e.available = None;
            e.notes = None;
            e.message = Some("Source checkout is up to date.".into());
            e.checked_at = Some(agora());
        });
        return Ok(());
    }
    let curto: String = remoto.chars().take(7).collect();
    let assunto = git_saida(&dir, &["log", "-1", "--format=%s", &remoto]).unwrap_or_default();
    atualizar(|e| {
        e.status = "available".into();
        e.available = Some(curto.clone());
        e.notes = (!assunto.is_empty()).then_some(assunto);
        e.message = Some(format!("New commit {curto} is available on origin."));
        e.checked_at = Some(agora());
    });
    Ok(())
}

fn git_saida(dir: &Path, args: &[&str]) -> Result<String, String> {
    let saida = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if !saida.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&saida.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&saida.stdout).trim().to_string())
}

fn asset_url(assets: &[Value], nome: &str) -> Option<String> {
    assets.iter().find_map(|a| {
        (a["name"].as_str() == Some(nome))
            .then(|| a["browser_download_url"].as_str().map(str::to_string))
            .flatten()
    })
}

/// Installs a downloaded release and schedules a UI restart.
pub fn aplicar() -> Result<Value, String> {
    let (modo, status, tag, dir) = {
        let e = estado().lock().unwrap();
        (
            e.mode.clone(),
            e.status.clone(),
            e.available.clone(),
            e.source_dir.clone(),
        )
    };
    if status == "applying" {
        return Err("update is already being applied".into());
    }
    let servico = servico_ui_ativo();
    match modo.as_str() {
        "release" => {
            if status != "ready" {
                return Err("no downloaded update is ready".into());
            }
            let tag = tag.ok_or_else(|| "missing release tag".to_string())?;
            atualizar(|e| {
                e.status = "applying".into();
                e.message = Some(format!("Installing Auralis {tag}…"));
            });
            if let Err(erro) = instalar_release(&tag) {
                let msg = truncar(&erro, 240);
                atualizar(|e| {
                    e.status = "error".into();
                    e.message = Some(format!("Install failed: {msg}"));
                });
                return Err(erro);
            }
            if let Err(erro) = agendar_reinicio() {
                let msg = truncar(&erro, 240);
                atualizar(|e| {
                    e.status = "error".into();
                    e.message = Some(format!("Restart failed: {msg}"));
                });
                return Err(erro);
            }
            atualizar(|e| e.message = Some("Restarting Auralis…".into()));
            Ok(json!({"ok": true, "restarting": true, "service_active": servico}))
        }
        "source" => {
            if status != "available" {
                return Err("source checkout is already up to date".into());
            }
            let dir = dir.ok_or_else(|| "source checkout path missing".to_string())?;
            atualizar(|e| {
                e.status = "applying".into();
                e.message = Some("Pulling and rebuilding from source…".into());
            });
            if let Err(erro) = agendar_origem(Path::new(&dir)) {
                let msg = truncar(&erro, 240);
                atualizar(|e| {
                    e.status = "error".into();
                    e.message = Some(format!("Source update failed: {msg}"));
                });
                return Err(erro);
            }
            Ok(json!({"ok": true, "restarting": true, "service_active": servico}))
        }
        _ => Err("updates are disabled".into()),
    }
}

fn instalar_release(tag: &str) -> Result<(), String> {
    let dir = cache_dir().join(sanitizar_tag(tag));
    if !dir.join("ready").is_file() {
        return Err("downloaded update is incomplete".into());
    }
    instalar_pacote(&dir.join("extract").join("auralis"), &bin_dir(), &data_dir())
}

fn instalar_pacote(base: &Path, bin_dst: &Path, data: &Path) -> Result<(), String> {
    let bin_src = base.join("bin");
    if !bin_src.join("luaria").is_file() {
        return Err("staged update is missing luaria".into());
    }
    fs::create_dir_all(bin_dst).map_err(|e| format!("create {}: {e}", bin_dst.display()))?;

    let mut pendentes: Vec<(PathBuf, PathBuf)> = Vec::new();
    for nome in ["luaria", "luaria-cli", "luaria-mcp", "luaria-gtk"] {
        let src = bin_src.join(nome);
        if !src.is_file() {
            continue;
        }
        let dst = bin_dst.join(nome);
        let tmp = bin_dst.join(format!(".{nome}.auralis-update"));
        stage_copia(&src, &tmp, 0o755)?;
        pendentes.push((tmp, dst));
    }

    let icons_src = base.join("icons");
    for lado in [48u32, 64, 128, 256, 512] {
        let src = icons_src.join(format!("{lado}.png"));
        if !src.is_file() {
            continue;
        }
        let dir = data.join(format!("icons/hicolor/{lado}x{lado}/apps"));
        fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let dst = dir.join("luaria.png");
        let tmp = dir.join(".luaria.png.auralis-update");
        stage_copia(&src, &tmp, 0o644)?;
        pendentes.push((tmp, dst));
    }
    let svg_src = base.join("luaria.svg");
    if svg_src.is_file() {
        let dir = data.join("icons/hicolor/scalable/apps");
        fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let tmp = dir.join(".luaria.svg.auralis-update");
        stage_copia(&svg_src, &tmp, 0o644)?;
        pendentes.push((tmp, dir.join("luaria.svg")));
    }
    for nome in ["LICENSE", "NOTICE", "THIRD_PARTY_NOTICES.md"] {
        let src = base.join(nome);
        if !src.is_file() {
            continue;
        }
        let dir = data.join("doc/auralis");
        fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let tmp = dir.join(format!(".{nome}.auralis-update"));
        stage_copia(&src, &tmp, 0o644)?;
        pendentes.push((tmp, dir.join(nome)));
    }
    let mit_src = base.join("LICENSES/Luaria-MIT.txt");
    if mit_src.is_file() {
        let dir = data.join("doc/auralis/LICENSES");
        fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let tmp = dir.join(".Luaria-MIT.txt.auralis-update");
        stage_copia(&mit_src, &tmp, 0o644)?;
        pendentes.push((tmp, dir.join("Luaria-MIT.txt")));
    }

    for (tmp, dst) in &pendentes {
        if let Err(e) = fs::rename(tmp, dst) {
            for (t, _) in &pendentes {
                let _ = fs::remove_file(t);
            }
            return Err(format!("install {}: {e}", dst.display()));
        }
    }
    let _ = Command::new("gtk-update-icon-cache")
        .args(["-q", "-t", "-f"])
        .arg(data.join("icons/hicolor"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}

fn stage_copia(src: &Path, dst: &Path, modo: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::copy(src, dst).map_err(|e| format!("copy {}: {e}", src.display()))?;
    let mut perms = fs::metadata(dst)
        .map_err(|e| format!("metadata {}: {e}", dst.display()))?
        .permissions();
    perms.set_mode(modo);
    fs::set_permissions(dst, perms).map_err(|e| format!("chmod {}: {e}", dst.display()))
}

fn agendar_reinicio() -> Result<(), String> {
    let dir = cache_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("create update dir: {e}"))?;
    let script = dir.join("restart-ui.sh");
    let log = dir.join("update.log");
    let bin = bin_dir().join("luaria");
    let conteudo = format!(
        r#"#!/usr/bin/env bash
set -u
sleep 1
if command -v systemctl >/dev/null 2>&1 && systemctl --user is-active --quiet luaria-ui.service 2>/dev/null; then
    systemctl --user restart luaria-ui.service
    exit 0
fi
nohup env LUARIA_WRAP=1 {bin} >> {log} 2>&1 &
"#,
        bin = sh_quote(&bin),
        log = sh_quote(&log),
    );
    escrever_script(&script, &conteudo)?;
    agendar_fora_do_servico(&script, &log)
}

fn agendar_origem(dir: &Path) -> Result<(), String> {
    let cache = cache_dir();
    fs::create_dir_all(&cache).map_err(|e| format!("create update dir: {e}"))?;
    let script = cache.join("source-update.sh");
    let log = cache.join("source-update.log");
    let bin = bin_dir().join("luaria");
    let conteudo = format!(
        r#"#!/usr/bin/env bash
set -uo pipefail
exec >> {log} 2>&1
echo "$(date -Is) Auralis source update starting"
cd {src} || exit 1
branch="$(git rev-parse --abbrev-ref HEAD 2>/dev/null || echo main)"
if ! git pull --ff-only origin "$branch"; then
    echo "git pull failed"
    exit 1
fi
if ! tools/build.sh; then
    echo "build failed"
    exit 1
fi
if ! tools/instalar.sh; then
    echo "install failed"
    exit 1
fi
if command -v systemctl >/dev/null 2>&1 && systemctl --user is-active --quiet luaria-ui.service 2>/dev/null; then
    systemctl --user restart luaria-ui.service
else
    nohup env LUARIA_WRAP=1 {bin} >> {log} 2>&1 &
fi
"#,
        log = sh_quote(&log),
        src = sh_quote(dir),
        bin = sh_quote(&bin),
    );
    escrever_script(&script, &conteudo)?;
    agendar_fora_do_servico(&script, &log)
}

fn escrever_script(caminho: &Path, conteudo: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::write(caminho, conteudo).map_err(|e| format!("write {}: {e}", caminho.display()))?;
    let mut perms = fs::metadata(caminho)
        .map_err(|e| format!("metadata {}: {e}", caminho.display()))?
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(caminho, perms).map_err(|e| format!("chmod {}: {e}", caminho.display()))
}

/// Runs the restart helper in a transient systemd user unit so restarting
/// `luaria-ui.service` does not kill the helper itself. Falls back to setsid.
fn agendar_fora_do_servico(script: &Path, log: &Path) -> Result<(), String> {
    let abrir_log = || {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .map_err(|e| format!("open update log: {e}"))
    };
    let arquivo = abrir_log()?;
    let unit = format!("auralis-update-{}", agora());
    let resultado = Command::new("systemd-run")
        .args(["--user", "--quiet", "--collect", "--unit", &unit])
        .arg("/bin/bash")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::from(
            arquivo
                .try_clone()
                .map_err(|e| format!("clone update log: {e}"))?,
        ))
        .stderr(Stdio::from(arquivo))
        .status();
    if matches!(resultado, Ok(s) if s.success()) {
        return Ok(());
    }
    let arquivo2 = abrir_log()?;
    Command::new("setsid")
        .arg("/bin/bash")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::from(
            arquivo2
                .try_clone()
                .map_err(|e| format!("clone update log: {e}"))?,
        ))
        .stderr(Stdio::from(arquivo2))
        .spawn()
        .map_err(|e| format!("start update helper: {e}"))?;
    Ok(())
}

fn servico_ui_ativo() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", "luaria-ui.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn curl_get(url: &str, json_api: bool) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsSL",
        "--connect-timeout",
        "10",
        "--max-time",
        "60",
        "-A",
        "Auralis-Updater",
    ]);
    if json_api {
        cmd.args(["-H", "Accept: application/vnd.github+json"]);
    }
    cmd.arg(url);
    let saida = cmd
        .output()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !saida.status.success() {
        let erro = String::from_utf8_lossy(&saida.stderr).trim().to_string();
        return Err(if erro.is_empty() {
            format!("curl exited with {:?}", saida.status.code())
        } else {
            truncar(&erro, 260)
        });
    }
    Ok(saida.stdout)
}

fn baixar(url: &str, destino: &Path) -> Result<(), String> {
    let saida = Command::new("curl")
        .args([
            "-fsSL",
            "--retry",
            "2",
            "--retry-delay",
            "2",
            "--connect-timeout",
            "15",
            "--max-time",
            "600",
            "-A",
            "Auralis-Updater",
            "-o",
        ])
        .arg(destino)
        .arg(url)
        .output()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !saida.status.success() {
        let _ = fs::remove_file(destino);
        let erro = String::from_utf8_lossy(&saida.stderr).trim().to_string();
        return Err(if erro.is_empty() {
            "download failed".into()
        } else {
            truncar(&erro, 260)
        });
    }
    Ok(())
}

fn sha256_arquivo(caminho: &Path) -> Result<String, String> {
    let saida = Command::new("sha256sum")
        .arg(caminho)
        .output()
        .map_err(|e| format!("could not run sha256sum: {e}"))?;
    if !saida.status.success() {
        return Err("sha256sum failed".into());
    }
    let texto = String::from_utf8_lossy(&saida.stdout);
    let hash = texto.split_whitespace().next().unwrap_or("").to_lowercase();
    if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("invalid sha256 output".into());
    }
    Ok(hash)
}

fn extrair_tar(arquivo: &Path, destino: &Path) -> Result<(), String> {
    let saida = Command::new("tar")
        .arg("--no-same-owner")
        .arg("-xzf")
        .arg(arquivo)
        .arg("-C")
        .arg(destino)
        .output()
        .map_err(|e| format!("could not run tar: {e}"))?;
    if !saida.status.success() {
        let erro = String::from_utf8_lossy(&saida.stderr).trim().to_string();
        return Err(if erro.is_empty() {
            "tar failed".into()
        } else {
            truncar(&erro, 260)
        });
    }
    Ok(())
}

fn parse_sha256sums(texto: &str, asset: &str) -> Option<String> {
    for linha in texto.lines() {
        let mut partes = linha.split_whitespace();
        let Some(hash) = partes.next() else {
            continue;
        };
        let nome = partes.next().unwrap_or("").trim_start_matches('*');
        if nome == asset
            && hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(hash.to_string());
        }
    }
    None
}

fn mais_nova(remota: &str, atual: &str) -> bool {
    let a = versao_partes(remota);
    let b = versao_partes(atual);
    if a.is_empty() {
        return false;
    }
    for i in 0..a.len().max(b.len()) {
        let x = *a.get(i).unwrap_or(&0);
        let y = *b.get(i).unwrap_or(&0);
        if x != y {
            return x > y;
        }
    }
    false
}

fn versao_partes(v: &str) -> Vec<u64> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or("")
        .split('.')
        .filter_map(|p| p.parse::<u64>().ok())
        .collect()
}

fn sanitizar_tag(tag: &str) -> String {
    let limpo: String = tag
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let limpo = limpo.trim_matches('.');
    if limpo.is_empty() {
        "release".into()
    } else {
        limpo.to_string()
    }
}

fn sh_quote(caminho: &Path) -> String {
    let s = caminho.to_string_lossy();
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::sync::Mutex;

    static ENV_TESTE: Mutex<()> = Mutex::new(());

    #[test]
    fn compara_versoes_com_tags() {
        assert!(mais_nova("v1.0.0", "0.1.0"));
        assert!(mais_nova("v0.2.0", "0.1.9"));
        assert!(!mais_nova("v0.1.0", "0.1.0"));
        assert!(!mais_nova("0.1", "0.1.0"));
        assert!(!mais_nova("not-a-version", "0.1.0"));
        assert!(mais_nova("v2.0.0-beta.1", "1.9.9"));
    }

    #[test]
    fn le_checksum_do_asset() {
        let texto = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  other.tgz\n\
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb  auralis-linux-x86_64.tar.gz\n";
        assert_eq!(
            parse_sha256sums(texto, ASSET).as_deref(),
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
        assert!(parse_sha256sums(texto, "missing").is_none());
        assert!(parse_sha256sums("short  auralis-linux-x86_64.tar.gz", ASSET).is_none());
    }

    #[test]
    fn tag_nao_escapa_da_pasta_de_cache() {
        assert_eq!(sanitizar_tag("v1.2.3"), "v1.2.3");
        assert_eq!(sanitizar_tag("../evil/tag"), "_evil_tag");
        assert_eq!(sanitizar_tag("..."), "release");
    }

    #[test]
    fn cita_caminhos_no_shell() {
        assert_eq!(sh_quote(Path::new("/tmp/a b")), "'/tmp/a b'");
        assert_eq!(sh_quote(Path::new("/tmp/it's")), "'/tmp/it'\\''s'");
    }

    #[test]
    fn instala_pacote_em_pastas_temporarias() {
        use std::os::unix::fs::PermissionsExt;
        let raiz = std::env::temp_dir().join(format!(
            "auralis-update-test-{}-{}",
            std::process::id(),
            agora()
        ));
        let base = raiz.join("pacote");
        let bin = raiz.join("bin");
        let data = raiz.join("data");
        fs::create_dir_all(base.join("bin")).unwrap();
        fs::create_dir_all(base.join("icons")).unwrap();
        fs::write(base.join("bin/luaria"), b"binario novo").unwrap();
        fs::write(base.join("bin/luaria-cli"), b"cli nova").unwrap();
        fs::write(base.join("icons/48.png"), b"png").unwrap();
        fs::write(base.join("luaria.svg"), b"<svg/>").unwrap();

        instalar_pacote(&base, &bin, &data).unwrap();

        assert_eq!(fs::read(bin.join("luaria")).unwrap(), b"binario novo");
        assert_eq!(fs::read(bin.join("luaria-cli")).unwrap(), b"cli nova");
        assert_eq!(
            fs::metadata(bin.join("luaria")).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(fs::read(data.join("icons/hicolor/48x48/apps/luaria.png")).unwrap(), b"png");
        assert_eq!(fs::read(data.join("icons/hicolor/scalable/apps/luaria.svg")).unwrap(), b"<svg/>");
        let _ = fs::remove_dir_all(&raiz);
    }

    #[test]
    fn fluxo_release_baixa_confere_e_extrai() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let _trava = ENV_TESTE.lock().unwrap_or_else(|e| e.into_inner());

        let raiz = std::env::temp_dir().join(format!(
            "auralis-release-test-{}-{}",
            std::process::id(),
            agora()
        ));
        let _ = fs::remove_dir_all(&raiz);
        fs::create_dir_all(raiz.join("pkg/auralis/bin")).unwrap();
        fs::create_dir_all(raiz.join("pkg/auralis/icons")).unwrap();
        fs::write(raiz.join("pkg/auralis/bin/luaria"), b"binario fake").unwrap();
        fs::write(raiz.join("pkg/auralis/bin/luaria-cli"), b"cli fake").unwrap();
        fs::write(raiz.join("pkg/auralis/icons/48.png"), b"png").unwrap();
        fs::write(raiz.join("pkg/auralis/luaria.svg"), b"<svg/>").unwrap();
        fs::write(raiz.join("pkg/auralis/LICENSE"), b"GPL-3.0-or-later").unwrap();
        fs::write(raiz.join("pkg/auralis/NOTICE"), b"NOTICE").unwrap();
        fs::write(raiz.join("pkg/auralis/THIRD_PARTY_NOTICES.md"), b"notices").unwrap();
        fs::create_dir_all(raiz.join("pkg/auralis/LICENSES")).unwrap();
        fs::write(raiz.join("pkg/auralis/LICENSES/Luaria-MIT.txt"), b"MIT").unwrap();
        let arquivo_tar = raiz.join(ASSET);
        let saida_tar = Command::new("tar")
            .arg("-C")
            .arg(raiz.join("pkg"))
            .arg("-czf")
            .arg(&arquivo_tar)
            .arg("auralis")
            .status()
            .unwrap();
        assert!(saida_tar.success());
        let bytes_tar = fs::read(&arquivo_tar).unwrap();
        let hash = sha256_arquivo(&arquivo_tar).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let porta = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{porta}");
        let api_body = json!({
            "tag_name": "v9.9.9",
            "body": "Test release notes",
            "html_url": "https://github.com/test/auralis/releases/tag/v9.9.9",
            "assets": [
                {"name": ASSET, "browser_download_url": format!("{base}/assets/{ASSET}")},
                {"name": "SHA256SUMS", "browser_download_url": format!("{base}/assets/SHA256SUMS")}
            ]
        })
        .to_string();
        let sums_body = format!("{hash}  {ASSET}\n");
        let sums_bytes = sums_body.clone().into_bytes();
        let api_bytes = api_body.clone().into_bytes();
        let tar_bytes = bytes_tar.clone();
        let servidor = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let rota = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("");
                let (tipo, corpo): (&str, &[u8]) = if rota.ends_with("/releases/latest") {
                    ("application/json", &api_bytes)
                } else if rota.ends_with("/SHA256SUMS") {
                    ("text/plain", &sums_bytes)
                } else if rota.ends_with(ASSET) {
                    ("application/octet-stream", &tar_bytes)
                } else {
                    ("text/plain", b"not found")
                };
                let status = if rota.contains("/repos/test/auralis/releases/latest")
                    || rota.contains("/SHA256SUMS")
                    || rota.contains(ASSET)
                {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {tipo}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    corpo.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(corpo);
                let _ = stream.flush();
            }
        });

        std::env::set_var("AURALIS_UPDATE_API", &base);
        std::env::set_var("AURALIS_UPDATE_REPO", "test/auralis");
        std::env::set_var("AURALIS_UPDATE_MODE", "release");
        std::env::set_var("XDG_CACHE_HOME", raiz.join("cache"));
        std::env::set_var("AURALIS_BIN_DIR", raiz.join("bin"));
        std::env::set_var("XDG_DATA_HOME", raiz.join("data"));

        verificar_release().unwrap();
        servidor.join().unwrap();
        let st = status();
        assert_eq!(st["status"], "ready");
        assert_eq!(st["available"], "v9.9.9");
        assert_eq!(st["notes"], "Test release notes");

        instalar_release("v9.9.9").unwrap();
        assert_eq!(fs::read(raiz.join("bin/luaria")).unwrap(), b"binario fake");
        assert_eq!(fs::read(raiz.join("bin/luaria-cli")).unwrap(), b"cli fake");
        assert!(raiz.join("data/icons/hicolor/48x48/apps/luaria.png").is_file());
        assert!(raiz.join("data/icons/hicolor/scalable/apps/luaria.svg").is_file());
        assert_eq!(fs::read(raiz.join("data/doc/auralis/LICENSE")).unwrap(), b"GPL-3.0-or-later");
        assert!(raiz.join("data/doc/auralis/LICENSES/Luaria-MIT.txt").is_file());

        for chave in [
            "AURALIS_UPDATE_API",
            "AURALIS_UPDATE_REPO",
            "AURALIS_UPDATE_MODE",
            "XDG_CACHE_HOME",
            "AURALIS_BIN_DIR",
            "XDG_DATA_HOME",
        ] {
            std::env::remove_var(chave);
        }
        let _ = fs::remove_dir_all(&raiz);
    }

    fn git(dir: &Path, args: &[&str]) {
        let saida = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            saida.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&saida.stderr)
        );
    }

    #[test]
    fn fluxo_fonte_detecta_commit_novo() {
        let _trava = ENV_TESTE.lock().unwrap_or_else(|e| e.into_inner());
        let raiz = std::env::temp_dir().join(format!(
            "auralis-source-test-{}-{}",
            std::process::id(),
            agora()
        ));
        let _ = fs::remove_dir_all(&raiz);
        let work = raiz.join("work");
        let remote = raiz.join("remote.git");
        let checkout = raiz.join("checkout");
        fs::create_dir_all(work.join("crates/luaria")).unwrap();
        fs::write(work.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::write(work.join("crates/luaria/Cargo.toml"), "[package]\nname=\"x\"\n").unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        git(&work, &["config", "user.name", "Test"]);
        git(&work, &["config", "user.email", "test@example.invalid"]);
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", "first"]);
        let clone = Command::new("git")
            .args(["clone", "-q", "--bare"])
            .arg(&work)
            .arg(&remote)
            .status()
            .unwrap();
        assert!(clone.success());
        git(&work, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&work, &["push", "-q", "-u", "origin", "main"]);
        let clone2 = Command::new("git")
            .arg("clone")
            .arg("-q")
            .arg(&remote)
            .arg(&checkout)
            .status()
            .unwrap();
        assert!(clone2.success());

        std::env::set_var("AURALIS_SOURCE_DIR", &checkout);
        std::env::set_var("AURALIS_UPDATE_REPO", "test/auralis");
        std::env::set_var("AURALIS_UPDATE_MODE", "source");
        atualizar(|e| {
            e.mode = "source".into();
            e.status = "idle".into();
            e.available = None;
            e.notes = None;
        });

        verificar_fonte().unwrap();
        assert_eq!(status()["status"], "up_to_date");

        fs::write(work.join("novo.txt"), "novo\n").unwrap();
        git(&work, &["add", "novo.txt"]);
        git(&work, &["commit", "-q", "-m", "second commit"]);
        git(&work, &["push", "-q", "origin", "main"]);

        verificar_fonte().unwrap();
        let st = status();
        assert_eq!(st["status"], "available");
        assert_eq!(st["notes"], "second commit");
        assert_eq!(st["available"].as_str().unwrap().len(), 7);
        assert_eq!(st["source_dir"], checkout.display().to_string());

        for chave in [
            "AURALIS_SOURCE_DIR",
            "AURALIS_UPDATE_REPO",
            "AURALIS_UPDATE_MODE",
        ] {
            std::env::remove_var(chave);
        }
        let _ = fs::remove_dir_all(&raiz);
    }
}
