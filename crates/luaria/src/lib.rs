pub mod arquivos;
pub mod caps;
pub mod clientes;
pub mod conexao;
pub mod eh_frame;
pub mod estado_jogo;
pub mod sonda;
pub mod engine;
pub mod nativas;
pub mod elf;
pub mod hook;
pub mod luau;
pub mod opcodes;
pub mod plt;
pub mod ponte;
pub mod ponte_codec;
pub mod ponte_layout;
pub mod ponte_nativas;
pub mod prelude;
pub mod process;
pub mod remote;
pub mod remoto;
pub mod scan;
pub mod vm;
pub mod xref;

pub use elf::Elf;
pub use vm::Anchors;

/// Descobre o payload ativo. Primeiro usa o `libroblox.so` mapeado pelo
/// cliente que está aberto agora (`/proc/<pid>/maps`); se nenhum cliente
/// estiver rodando, lê o `current.json` dos dados do Mocktail (Flatpak antigo
/// ou Nightcap), depois de instalações nativas.
pub fn payload_ativo() -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("LUARIA_PAYLOAD") {
        let p = std::path::PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    // 1) cliente vivo: o caminho exato que ele mapeou
    for c in crate::process::candidatos_payload() {
        let Ok(txt) = std::fs::read_to_string(format!("/proc/{}/maps", c.pid)) else { continue };
        for linha in txt.lines() {
            if !linha.contains("libroblox.so") {
                continue;
            }
            if let Some(pos) = linha.find('/') {
                let p = std::path::PathBuf::from(linha[pos..].trim());
                if p.is_file() {
                    return Some(p);
                }
            }
            break;
        }
    }
    // 2) current.json dos dados conhecidos
    let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
    let bases = [
        home.join(".var/app/io.github.CoderDayton.nightcap/data/mocktail"),
        home.join(".var/app/space.bigrat.mocktail/data/mocktail"),
        home.join(".local/share/mocktail"),
        home.join(".var/app/org.vinegarhq.Sober/data/sober"),
    ];
    for base in bases {
        let txt = match std::fs::read_to_string(base.join("current.json")) {
            Ok(txt) => txt,
            Err(_) => continue,
        };
        let Ok(j) = serde_json::from_str::<serde_json::Value>(&txt) else { continue };
        let Some(rel) = j.get("payload_path").and_then(serde_json::Value::as_str) else { continue };
        let rel = std::path::Path::new(rel);
        if rel.is_absolute() || rel.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            continue;
        }
        let so = base.join(rel).join("libroblox.so");
        if so.is_file() {
            return Some(so);
        }
    }
    None
}
