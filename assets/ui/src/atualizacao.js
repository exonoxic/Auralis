// Atualizações: o servidor checa o GitHub Releases (ou o checkout git) em
// segundo plano; aqui só mostramos o estado e pedimos confirmação antes de
// instalar/reiniciar.

import { $, api, postar, tempoRelativo } from "./util.js";
import { estado } from "./estado.js";
import { dialogo, toast } from "./dialogo.js";

let timer = 0;
let aplicando = false;

const pronta = (u) => u?.status === "ready" || u?.status === "available";
const ocupada = (u) => u?.status === "checking" || u?.status === "downloading";

function rotuloStatus(u) {
  if (!u?.status) return "—";
  switch (u.status) {
    case "idle":
      return "Not checked yet.";
    case "checking":
      return "Checking for updates…";
    case "downloading":
      return `Downloading ${u.available || "update"}…`;
    case "up_to_date":
      return u.message || "Auralis is up to date.";
    case "ready":
      return u.message || `Auralis ${u.available} is ready to install.`;
    case "available":
      return u.message || `New source commit ${u.available} is available.`;
    case "applying":
      return u.message || "Applying update…";
    case "error":
      return u.message || "Update check failed.";
    case "off":
      return u.message || "Automatic updates are disabled.";
    default:
      return u.message || "—";
  }
}

function modoTexto(u) {
  if (!u?.mode) return "—";
  if (u.mode === "source") return "Git source checkout — pull and rebuild";
  if (u.mode === "release") return "GitHub Releases";
  return "Disabled";
}

function textoBotao(u) {
  if (aplicando || u?.status === "applying") return "Restarting…";
  if (u?.mode === "source") return "Update from source";
  return u?.available ? `Update to ${u.available}` : "Update";
}

function render() {
  const u = estado.atualizacao || {};
  const btn = $("#btn-atualizar");
  const txt = $("#btn-atualizar-texto");
  if (btn) {
    const visivel = pronta(u) && !aplicando && u.status !== "applying";
    btn.hidden = !visivel;
    btn.disabled = aplicando || u.status === "applying";
    if (txt) txt.textContent = textoBotao(u);
  }

  const set = (id, valor) => {
    const el = $(`#${id}`);
    if (el) el.textContent = valor;
  };
  set("update-current", u.current ? `v${u.current}` : "—");
  set("update-mode", modoTexto(u));
  set("update-status", rotuloStatus(u));
  const detalhes = $("#update-details");
  if (detalhes) {
    const partes = [];
    if (u.repo) partes.push(u.repo);
    if (u.checked_at) partes.push(`checked ${tempoRelativo(u.checked_at)}`);
    if (u.available) partes.push(`available: ${u.available}`);
    detalhes.textContent = partes.length ? partes.join(" · ") : "—";
  }
  const verificar = $("#btn-verificar-update");
  if (verificar) {
    verificar.disabled = aplicando || ocupada(u) || u.status === "applying" || u.mode === "off";
    verificar.textContent = ocupada(u) ? "Checking…" : "Check now";
  }
  const aplicar = $("#btn-aplicar-update");
  if (aplicar) {
    aplicar.hidden = !pronta(u) || aplicando || u.status === "applying";
    aplicar.disabled = aplicando || u.status === "applying";
    aplicar.textContent =
      aplicando || u.status === "applying"
        ? "Restarting…"
        : u.status === "ready"
          ? "Update & restart"
          : "Pull, rebuild & restart";
  }
  const notas = $("#update-notes");
  if (notas) {
    const texto = [u.notes, u.url].filter(Boolean).join("\n");
    notas.hidden = !texto;
    notas.textContent = texto;
  }
}

async function atualizarEstado() {
  try {
    const anterior = estado.atualizacao?.status;
    const u = await api("/api/update");
    estado.atualizacao = u;
    render();
    if (pronta(u) && anterior !== "ready" && anterior !== "available") {
      toast(u.status === "ready" ? `Update ${u.available} ready — restart to install` : "Update available", "info");
    }
  } catch {
    // servidor reiniciando durante uma atualização
  }
}

async function verificarAgora() {
  try {
    const u = await postar("/api/update/check", {});
    estado.atualizacao = u;
    render();
    setTimeout(atualizarEstado, 800);
    setTimeout(atualizarEstado, 2500);
  } catch (erro) {
    toast(`update check: ${erro.message}`, "erro");
  }
}

async function aplicarAtualizacao() {
  const u = estado.atualizacao;
  if (!pronta(u) || aplicando) return;
  if (estado.executando) {
    toast("Wait for the running script to finish before updating.", "erro");
    return;
  }
  const ok = await dialogo({
    titulo: u.mode === "source" ? "Update Auralis from source?" : `Update to Auralis ${u.available}?`,
    sub:
      u.status === "ready"
        ? "The update is downloaded. Auralis will restart to install it. Save your work first."
        : "Auralis will pull the latest source, rebuild, and restart. Save your work first.",
    campo: false,
    confirmar: u.status === "ready" ? "Update & restart" : "Pull, rebuild & restart",
  });
  if (!ok) return;
  aplicando = true;
  render();
  try {
    const resposta = await postar("/api/update/apply", {});
    if (resposta.service_active === false) {
      setTimeout(() => postar("/api/janela", { acao: "fechar" }).catch(() => {}), 450);
    }
    toast("Updating Auralis — the window will reopen when it's ready.", "info");
    setTimeout(atualizarEstado, 1000);
  } catch (erro) {
    aplicando = false;
    toast(`update failed: ${erro.message}`, "erro");
    setTimeout(atualizarEstado, 500);
  }
}

export function ligarAtualizacao() {
  $("#btn-atualizar")?.addEventListener("click", aplicarAtualizacao);
  $("#btn-verificar-update")?.addEventListener("click", verificarAgora);
  $("#btn-aplicar-update")?.addEventListener("click", aplicarAtualizacao);
  render();
  atualizarEstado();
  clearInterval(timer);
  timer = setInterval(atualizarEstado, 15000);
}
