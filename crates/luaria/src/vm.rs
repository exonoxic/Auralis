//! Resolução das âncoras da VM Luau dentro do payload.
//!
//! Nada aqui é offset fixo. O método:
//!   1. string única em `.rodata` -> xref -> função que a usa;
//!   2. `lua_resume` sai da string "cannot resume dead coroutine";
//!   3. `luau_load` sai do wrapper que formata o erro de versão de bytecode:
//!      no layout antigo o wrapper chama `luau_load(L, nome, dados, tam, env)`;
//!      no layout moderno (2.742+) o wrapper é o `loadsafe(L, ctx)` e o
//!      `luau_load` público é quem pega o endereço dele e chama
//!      `luaD_rawrunprotected`;
//!   4. `luaG_typeerror` sai da string "attempt to index %s with '%s'";
//!   5. `luaD_call` sai do incremento de `nCcalls` (`inc` + `cmp 200`) e do
//!      teste `isC && c.cont` que só a entrada de `luaD_call` tem.

use std::collections::BTreeMap;

use crate::elf::Elf;
use crate::scan;
use crate::xref::XrefTable;

#[derive(Debug, Default, Clone)]
pub struct Anchors {
    pub luau_load: Option<u64>,
    pub luau_load_wrapper: Option<u64>,
    /// Layout moderno: o `loadsafe` chamado por `luau_load` aplica o `remap`
    /// dos opcodes; o chunk precisa chegar na forma serializada (*wire*).
    pub luau_load_moderno: bool,
    pub lua_g_typeerror: Option<u64>,
    pub lua_resume: Option<u64>,
    pub lua_d_call: Option<u64>,
    /// Deslocamento de `nCcalls` em `lua_State` lido do próprio incremento.
    pub lua_d_call_nccalls: Option<u64>,
    /// funções da biblioteca base que conseguimos nomear (informativo)
    pub base_lib: BTreeMap<String, u64>,
}

const STR_LOAD: &str = "%s: bytecode type version mismatch (expected [%d..%d], got %d)";
const STR_TYPEERROR: &str = "attempt to index %s with '%s'";
const STR_RESUME: &str = "cannot resume dead coroutine";

pub fn resolve(elf: &Elf) -> Anchors {
    let tabela = XrefTable::build(elf);
    resolve_com(elf, &tabela)
}

pub fn resolve_com(elf: &Elf, tabela: &XrefTable) -> Anchors {
    let mut a = Anchors::default();

    a.lua_g_typeerror = por_string(elf, tabela, STR_TYPEERROR);
    a.lua_resume = por_string(elf, tabela, STR_RESUME);

    if let Some((load, wrapper, moderno)) = resolve_luau_load_ex(elf, tabela) {
        a.luau_load = Some(load);
        a.luau_load_wrapper = Some(wrapper);
        a.luau_load_moderno = moderno;
    }

    if let Some((dc, off)) = resolve_lua_d_call(elf, tabela) {
        a.lua_d_call = Some(dc);
        a.lua_d_call_nccalls = Some(off);
    }

    a
}

/// `luaD_call` incrementa `L->nCcalls` (u16) e compara com 200
/// (`LUAI_MAXCCALLS`). O deslocamento de `nCcalls` e o layout de `lua_State`
/// mudam a cada build; o padrão do incremento é o mesmo e o teste
/// `isC && c.cont` logo depois identifica a entrada de `luaD_call` entre as
/// outras funções que incrementam `nCcalls` (como `luaD_performcally`).
pub fn resolve_lua_d_call(elf: &Elf, tabela: &XrefTable) -> Option<(u64, u64)> {
    let d = &elf.data;
    let idx = crate::eh_frame::Indice::novo(elf);
    let mut cands: Vec<(u64, u64)> = Vec::new();
    let mut i = 0usize;
    while i + 17 <= d.len() {
        if d[i] == 0x8B
            && d[i + 1] == 0x47
            && d[i + 3] == 0xFF
            && d[i + 4] == 0xC0
            && d[i + 5] == 0x66
            && d[i + 6] == 0x89
            && d[i + 7] == 0x47
            && d[i + 2] == d[i + 8]
            && d[i + 9..i + 17] == [0x0F, 0xB7, 0xC0, 0x3D, 0xC8, 0x00, 0x00, 0x00]
        {
            if let Some(va) = elf.off_to_va(i as u64) {
                if let Some(f) = idx.inicio(va).or_else(|| scan::find_fn_start(elf, va)) {
                    if !cands.iter().any(|(x, _)| *x == f) {
                        cands.push((f, d[i + 2] as u64));
                    }
                }
            }
        }
        i += 1;
    }
    // `luaD_call`: depois do `nCcalls++`/`cmp 200`, testa `ci != base_ci`,
    // `c->isC` (byte +3) e `c.cont` (qword). As outras funções com o mesmo
    // incremento (performcally, handler da VM) não têm esse par.
    let e_dcall = |f: u64| -> bool {
        let Some(b) = elf.bytes_at(f, 0x200) else { return false };
        let isc = b.windows(4).any(|w| {
            w[0] == 0x80 && (0x78..=0x7F).contains(&w[1]) && w[2] == 0x03 && w[3] == 0x00
        });
        let cont = b.windows(5).any(|w| {
            w[0] == 0x48 && w[1] == 0x83 && (0x78..=0x7F).contains(&w[2]) && w[4] == 0x00
        });
        isc && cont
    };
    let mut bons: Vec<(u64, u64)> = cands.iter().copied().filter(|(f, _)| e_dcall(*f)).collect();
    if bons.len() == 1 {
        return Some(bons[0]);
    }
    if bons.len() > 1 {
        bons.sort_by_key(|(f, _)| std::cmp::Reverse(tabela.referencias(*f).len()));
        return Some(bons[0]);
    }
    // Fallback para builds em que o teste isC/cont mudou de forma: prefere o
    // candidato mais referenciado (luaD_call é o ponto de chamada central).
    if cands.is_empty() {
        return None;
    }
    cands.sort_by_key(|(f, _)| std::cmp::Reverse(tabela.referencias(*f).len()));
    cands.first().copied()
}

fn por_string(elf: &Elf, tabela: &XrefTable, s: &str) -> Option<u64> {
    let va = scan::find_cstr(elf, s).first().copied()?;
    // fica com a função cujo xref está mais perto do início
    let mut melhor: Option<(u64, u64)> = None; // (distancia, inicio)
    for r in tabela.referencias(va) {
        if let Some(f) = scan::find_fn_start(elf, r) {
            let d = r.saturating_sub(f);
            if melhor.map(|(md, _)| d < md).unwrap_or(true) {
                melhor = Some((d, f));
            }
        }
    }
    melhor.map(|(_, f)| f)
}

/// Acha o `luau_load` real.
pub fn resolve_luau_load(elf: &Elf, tabela: &XrefTable) -> Option<(u64, u64)> {
    resolve_luau_load_ex(elf, tabela).map(|(load, wrapper, _)| (load, wrapper))
}

/// Igual a `resolve_luau_load`, mas informa se o layout é o novo (o `loadsafe`
/// referenciado por ponteiro aplica `remap`).
pub fn resolve_luau_load_ex(elf: &Elf, tabela: &XrefTable) -> Option<(u64, u64, bool)> {
    let formatador = por_string(elf, tabela, STR_LOAD)?;
    // Layout novo: alguém pega o endereço do formatador (= loadsafe). O
    // `loadsafe` é `(L, ctx)` e lê nome/dados/tamanho de ctx+0x30/0x38/0x40.
    if parece_loadsafe(elf, formatador) {
        let indice = crate::eh_frame::Indice::novo(elf);
        for origem in tabela.referencias(formatador) {
            if !elf.in_exec(origem) {
                continue;
            }
            let Some(inicio) = indice.inicio(origem) else { continue };
            if inicio != formatador && prologo_de_funcao(elf, inicio) {
                return Some((inicio, formatador, true));
            }
        }
    }
    // Em alguns builds o formatador é o leitor de bytecode chamado por `loadsafe`.
    let indice = crate::eh_frame::Indice::novo(elf);
    let inicio_fn = |addr: u64| -> Option<u64> {
        if let Some(f) = indice.inicio(addr) {
            if prologo_de_funcao(elf, f) {
                return Some(f);
            }
            for d in 1..=24 {
                if prologo_de_funcao(elf, f.saturating_sub(d)) {
                    return Some(f - d);
                }
            }
        }
        scan::find_fn_start(elf, addr)
    };
    for off in memchr::memchr_iter(0xE8, &elf.data) {
        let Some(b) = elf.data.get(off..off + 5) else { continue };
        let Some(origem) = elf.off_to_va(off as u64) else { continue };
        if !elf.in_exec(origem) {
            continue;
        }
        let rel = i32::from_le_bytes([b[1], b[2], b[3], b[4]]) as i64;
        if (origem as i64).wrapping_add(5).wrapping_add(rel) != formatador as i64 {
            continue;
        }
        let Some(cand_loadsafe) = inicio_fn(origem) else { continue };
        if cand_loadsafe != formatador && parece_loadsafe(elf, cand_loadsafe) {
            for ref_load in tabela.referencias(cand_loadsafe) {
                if !elf.in_exec(ref_load) {
                    continue;
                }
                let Some(inicio) = inicio_fn(ref_load) else { continue };
                if inicio != cand_loadsafe && prologo_de_funcao(elf, inicio) {
                    return Some((inicio, cand_loadsafe, true));
                }
            }
        }
    }
    // Layout antigo: o formatador é o wrapper de 5 argumentos.
    for (site, destino) in scan::direct_calls(elf, formatador, 0x4000) {
        if !elf.in_exec(destino) {
            continue;
        }
        if recebe_cinco_args(elf, site) {
            return Some((destino, formatador, false));
        }
    }
    None
}

fn parece_loadsafe(elf: &Elf, f: u64) -> bool {
    let Some(b) = elf.bytes_at(f, 0x40) else { return false };
    let mut tem_nome = false;
    let mut tem_dados = false;
    let mut tem_tam = false;
    for i in 0..b.len().saturating_sub(3) {
        if !matches!(b[i], 0x48 | 0x4C) || b[i + 1] != 0x8B || (b[i + 2] & 0xC7) != 0x46 {
            continue;
        }
        match b[i + 3] {
            0x30 => tem_nome = true,
            0x38 => tem_dados = true,
            0x40 => tem_tam = true,
            _ => {}
        }
    }
    tem_nome && tem_dados && tem_tam
}

fn prologo_de_funcao(elf: &Elf, f: u64) -> bool {
    matches!(elf.bytes_at(f, 4), Some([0x55, 0x48, 0x89, 0xE5]))
}

/// Confere se a instrução em `site` é precedida pela montagem de 5 argumentos
/// (rsi/rdx/rcx/r8 escritos antes da chamada).
fn recebe_cinco_args(elf: &Elf, site: u64) -> bool {
    use iced_x86::{Mnemonic, OpKind, Register};
    let ini = site.saturating_sub(0x80);
    let bytes = match elf.bytes_at(ini, (site - ini) as usize) {
        Some(b) => b,
        None => return false,
    };
    let instrs = scan::decode_bytes(bytes, ini);
    let (mut rsi, mut rdx, mut rcx, mut r8) = (false, false, false, false);
    for i in instrs.iter().rev().take(16) {
        if i.mnemonic() == Mnemonic::Call || i.mnemonic() == Mnemonic::Jmp {
            break;
        }
        for k in 0..i.op_count() {
            if i.op_kind(k) != OpKind::Register {
                continue;
            }
            match if k == 0 { i.op0_register() } else { i.op1_register() } {
                Register::RSI => rsi = true,
                Register::RDX => rdx = true,
                Register::RCX => rcx = true,
                Register::R8 | Register::R8D => r8 = true,
                _ => {}
            }
        }
    }
    rsi && rdx && rcx && r8
}

impl Anchors {
    pub fn resumo(&self) -> String {
        let mut s = String::new();
        let campo = |n: &str, v: Option<u64>| match v {
            Some(x) => format!("{n:<20} +0x{x:x}\n"),
            None => format!("{n:<20} NOT FOUND\n"),
        };
        s.push_str(&campo("luau_load", self.luau_load));
        s.push_str(&campo("luau_load_wrapper", self.luau_load_wrapper));
        s.push_str(&format!("luau_load_moderno    {}\n", self.luau_load_moderno));
        s.push_str(&campo("luaG_typeerror", self.lua_g_typeerror));
        s.push_str(&campo("lua_resume", self.lua_resume));
        s.push_str(&campo("luaD_call", self.lua_d_call));
        s.push_str(&campo("nCcalls offset", self.lua_d_call_nccalls));
        s.push_str(&format!("base lib: {} functions\n", self.base_lib.len()));
        s
    }

    pub fn to_json(&self) -> serde_json::Value {
        let hex = |v: Option<u64>| match v {
            Some(x) => serde_json::Value::String(format!("0x{x:x}")),
            None => serde_json::Value::Null,
        };
        let mut base = serde_json::Map::new();
        for (k, v) in &self.base_lib {
            base.insert(k.clone(), serde_json::Value::String(format!("0x{v:x}")));
        }
        serde_json::json!({
            "luau_load": hex(self.luau_load),
            "luau_load_wrapper": hex(self.luau_load_wrapper),
            "luau_load_moderno": self.luau_load_moderno,
            "lua_g_typeerror": hex(self.lua_g_typeerror),
            "lua_resume": hex(self.lua_resume),
            "luaD_call": hex(self.lua_d_call),
            "luaD_call_nccalls": hex(self.lua_d_call_nccalls),
            "base_lib": base,
        })
    }
}
