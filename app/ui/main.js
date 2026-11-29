// nc-launcher-rs UI — enxuta, vanilla JS, Tauri invoke direto.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const set = (id, text, cls) => {
  const el = $(id);
  el.textContent = text;
  if (cls !== undefined) el.className = cls;
};

let loggedIn = false;

// ---------------------------------------------------------------- nós
async function loadNodes() {
  try {
    const { nodes } = await invoke("list_nodes");
    const select = $("node-select");
    select.innerHTML = "";
    for (const n of nodes) {
      const opt = document.createElement("option");
      opt.value = n.endpoint;
      opt.textContent = `${n.endpoint.slice(8, 40)} — ${n.latencyMs ?? "?"}ms${n.custom ? " [custom]" : ""}`;
      if (n.selected) opt.selected = true;
      select.appendChild(opt);
    }
    select.onchange = async () => {
      await invoke("select_node", { endpoint: select.value });
      await loadStatus();
      await loadNodes(); // re-render com o [em uso] novo
    };
  } catch (e) {
    set("node-detail", `falha ao listar nós: ${e}`, "err");
  }
}

// ---------------------------------------------------------------- status
async function loadStatus() {
  try {
    const s = await invoke("get_status");
    set("tip", s.tip?.toLocaleString("pt-BR") ?? "-");
    set("node-detail", s.endpoint);
    if (s.address) {
      loggedIn = true;
      set("session-info", `${s.address} · nonce ${s.nonce}`);
      set("balance", Number(s.balance).toLocaleString("pt-BR", { maximumFractionDigits: 2 }));
    } else {
      loggedIn = false;
      set("session-info", "sem chave desbloqueada");
      set("balance", "—");
    }
  } catch (e) {
    set("node-detail", String(e), "err");
  }
}

// ---------------------------------------------------------------- keys
async function loadKeys() {
  const { keys } = await invoke("list_keys");
  const select = $("key-select");
  select.innerHTML = "";
  for (const k of keys) {
    const opt = document.createElement("option");
    opt.value = k.address;
    opt.textContent = k.address;
    select.appendChild(opt);
  }
}

$("btn-login").onclick = async () => {
  $("btn-login").disabled = true;
  try {
    const r = await invoke("login", {
      keyAddress: $("key-select").value,
      password: $("password").value,
    });
    set("session-info", `${r.address} — desbloqueada`, "ok");
    await loadStatus();
  } catch (e) {
    set("session-info", String(e), "err");
  } finally {
    $("btn-login").disabled = false;
  }
};

$("btn-logout").onclick = async () => {
  await invoke("logout");
  set("session-info", "sessão encerrada");
  await loadStatus();
};

// ---------------------------------------------------------------- wallet
$("btn-send").onclick = async () => {
  if (!loggedIn) { set("tx-status", "desbloqueie uma chave primeiro", "err"); return; }
  $("btn-send").disabled = true;
  set("tx-status", "assinhando e transmitindo…");
  try {
    const r = await invoke("send_ncg", {
      recipient: $("recipient").value.trim(),
      amount: $("amount").value.trim(),
      memo: $("memo").value.trim() || null,
    });
    set("tx-status", `TX ${r.txId.slice(0, 18)}… — aguardando confirmação…`, "warn");
  } catch (e) {
    set("tx-status", String(e), "err");
  } finally {
    $("btn-send").disabled = false;
  }
};

listen("tx://progress", (event) => {
  const p = event.payload;
  if (p.stage === "success") {
    set("tx-status", `SUCCESS no bloco ${p.outcome.blockIndex} ✓`, "ok");
    loadStatus();
  } else if (p.stage === "failure") {
    set("tx-status", `FAILURE no bloco ${p.outcome.blockIndex}`, "err");
  } else if (p.stage === "timeout") {
    set("tx-status", "timeout — a TX pode estar no mempool ainda", "warn");
  } else if (p.stage === "error") {
    set("tx-status", p.error, "err");
  }
});

// ---------------------------------------------------------------- game
async function loadGame() {
  try {
    const g = await invoke("game_check");
    if (g.updateAvailable) {
      set("game-status", `update v${g.remote} disponível (${g.sizeGb} GB) — local: ${g.local || "não instalado"}`, "warn");
    } else {
      set("game-status", `em dia — v${g.local}`, "ok");
    }
    $("btn-update").disabled = !g.updateAvailable;
  } catch (e) {
    set("game-status", `falha ao consultar: ${e}`, "err");
  }
}

$("btn-update").onclick = async () => {
  $("btn-update").disabled = true;
  $("dl-progress").style.display = "block";
  set("game-progress-text", "baixando…");
  try {
    await invoke("game_update");
    set("game-progress-text", "instalado ✓", "ok");
    await loadGame();
  } catch (e) {
    set("game-progress-text", String(e), "err");
  } finally {
    setTimeout(() => { $("dl-progress").style.display = "none"; }, 1500);
  }
};

listen("game://progress", (event) => {
  const p = event.payload;
  if (p.percent !== undefined) {
    $("dl-bar").style.width = `${p.percent}%`;
    set("game-progress-text", `${p.percent}% (${(p.transferred / 1e9).toFixed(2)} GB)`);
  }
});

$("btn-launch").onclick = async () => {
  try {
    const r = await invoke("game_launch");
    set("game-progress-text", `jogo rodando (pid ${r.pid})`, "ok");
  } catch (e) {
    set("game-progress-text", String(e), "err");
  }
};

// ---------------------------------------------------------------- boot
loadNodes();
loadStatus();
loadKeys();
loadGame();
setInterval(loadStatus, 30_000);
