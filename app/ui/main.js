// nc-launcher-rs UI — fluxo Login → Lobby, espelhando o launcher oficial
// (Planet/Address/Password + rodapé node/tip/version + menu lateral).
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);
const set = (id, text, cls) => {
  const el = $(id);
  el.textContent = text;
  if (cls !== undefined) el.className = cls;
};

let planets = [];      // [{id, name}]
let loggedIn = false;
let sessionAddress = null;

// ---------------------------------------------------------------- nós
async function loadNodesIntoSettings() {
  try {
    const { nodes } = await invoke("list_nodes");
    const tbody = document.querySelector("#node-table tbody");
    tbody.innerHTML = "";
    for (const n of nodes) {
      const tr = document.createElement("tr");
      const cls = !n.ok ? "err" : n.stale ? "stale" : "ok";
      tr.innerHTML = `
        <td class="mono" style="max-width:200px;overflow:hidden;text-overflow:ellipsis">${n.endpoint}</td>
        <td class="${cls}">${n.latencyMs ?? "-"}</td>
        <td class="${cls}">${n.tip ?? "-"}</td>
        <td>${n.selected ? "✓" : ""}${n.custom ? " c" : ""}</td>`;
      tr.style.cursor = "pointer";
      tr.onclick = async () => {
        await invoke("select_node", { endpoint: n.endpoint });
        await Promise.all([loadNodesIntoSettings(), loadStatus(), loadPlanets()]);
      };
      tbody.appendChild(tr);
    }
  } catch (e) {
    console.error("list_nodes:", e);
  }
}

// ---------------------------------------------------------------- planetas
async function loadPlanets() {
  try {
    const { nodes } = await invoke("list_nodes");
    // planetas únicos pelos nós do manifest
    const seen = new Map();
    for (const n of nodes) {
      if (!seen.has(n.chainId)) seen.set(n.chainId, n);
    }
    planets = [...seen.values()];
    const select = $("planet-select");
    select.innerHTML = "";
    const names = { 0: "Odin", 1: "Heimdall", 2: "Thor" };
    for (const n of planets) {
      const opt = document.createElement("option");
      opt.value = n.endpoint;
      opt.textContent = names[n.chainId] ?? n.endpoint.slice(8, 34);
      select.appendChild(opt);
    }
    select.onchange = async () => {
      await invoke("select_node", { endpoint: select.value });
      await Promise.all([loadStatus(), loadNodesIntoSettings()]);
    };
    updateBadge();
  } catch (e) {
    console.error("planets:", e);
  }
}

function updateBadge() {
  const sel = $("planet-select").value || "";
  const node = window.__lastStatus?.endpoint ?? sel;
  set("badge-planet", ($("planet-select").selectedOptions[0]?.textContent ?? "-").toUpperCase());
  set("badge-grpc", "—" /* preenchido no launch */);
}

// ---------------------------------------------------------------- status
async function loadStatus() {
  try {
    const s = await invoke("get_status");
    window.__lastStatus = s;
    set("st-node", s.endpoint?.replace(/^https?:\/\//, ""));
    set("st-tip", s.tip?.toLocaleString("pt-BR") ?? "-");
    set("st-version", "v" + (s.apvVersion ?? "…"));
    if (s.address) {
      loggedIn = true;
      sessionAddress = s.address;
      $("login-view").style.display = "none";
      $("lobby-view").style.display = "block";
      set("lobby-address", s.address);
      set("balance", Number(s.balance).toLocaleString("pt-BR", { maximumFractionDigits: 2 }));
    }
  } catch (e) {
    set("st-node", String(e), "err");
  }
}

// ---------------------------------------------------------------- keys/login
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
  set("login-error", "");
  try {
    const r = await invoke("login", {
      keyAddress: $("key-select").value,
      password: $("password").value,
    });
    loggedIn = true;
    $("login-view").style.display = "none";
    $("lobby-view").style.display = "block";
    set("lobby-address", r.address);
    await loadStatus();
  } catch (e) {
    set("login-error", String(e));
  } finally {
    $("btn-login").disabled = false;
    $("password").value = "";
  }
};

$("password").addEventListener("keydown", (e) => {
  if (e.key === "Enter") $("btn-login").click();
});

$("btn-logout").onclick = async () => {
  await invoke("logout");
  loggedIn = false;
  $("lobby-view").style.display = "none";
  $("login-view").style.display = "block";
  await loadStatus();
};

// ---------------------------------------------------------------- wallet
$("btn-send").onclick = async () => {
  set("tx-status", "");
  $("btn-send").disabled = true;
  try {
    const r = await invoke("send_ncg", {
      recipient: $("recipient").value.trim(),
      amount: $("amount").value.trim(),
      memo: $("memo").value.trim() || null,
    });
    set("tx-status", `TX ${r.txId.slice(0, 18)}… transmitida — aguardando…`, "warn");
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
    set("tx-status", "timeout — pode estar no mempool", "warn");
  } else if (p.stage === "error") {
    set("tx-status", p.error, "err");
  }
});

// ---------------------------------------------------------------- game
async function loadGame() {
  try {
    const g = await invoke("game_check");
    if (g.updateAvailable) {
      set("game-msg", `update v${g.remote} disponível (${g.sizeGb} GB)`, "warn");
    } else {
      set("game-msg", `em dia — v${g.local}`, "ok");
    }
  } catch (e) {
    set("game-msg", `game check: ${e}`, "err");
  }
}

$("btn-launch").onclick = async () => {
  if (!loggedIn) { set("game-msg", "faça login antes de jogar", "err"); return; }
  $("btn-launch").disabled = true;
  set("game-msg", "preparando (APV do nó + args)…");
  try {
    const r = await invoke("game_launch");
    set("game-msg", `jogo rodando (pid ${r.pid}) ✓`, "ok");
  } catch (e) {
    set("game-msg", String(e), "err");
  } finally {
    $("btn-launch").disabled = false;
  }
};

listen("game://progress", (event) => {
  const p = event.payload;
  if (p.percent !== undefined) {
    $("dl-progress").style.display = "block";
    $("dl-bar").style.width = `${p.percent}%`;
    set("game-msg", `${p.percent}% (${(p.transferred / 1e9).toFixed(2)} GB)`);
  }
  if (p.done !== undefined) {
    setTimeout(() => { $("dl-progress").style.display = "none"; }, 1200);
    loadGame();
  }
});

// ---------------------------------------------------------------- menu
$("btn-gear").onclick = () => $("side-menu").classList.toggle("show");
$("menu-send").onclick = () => {
  if (!loggedIn) { $("btn-gear").click(); return; }
  $("ov-send").classList.add("show");
};
$("menu-explorer").onclick = () => {
  const planet = sessionAddress ? "" : "";
  window.open("https://9cscan.com");
};
$("menu-discord").onclick = () => window.open("https://discord.gg/planetarium");
$("menu-settings").onclick = async () => {
  await loadNodesIntoSettings();
  $("ov-settings").classList.add("show");
};
document.querySelectorAll(".ov-close").forEach((b) => {
  b.onclick = () => $(b.dataset.close).classList.remove("show");
});

// ---------------------------------------------------------------- boot
loadPlanets();
loadKeys();
loadStatus();
loadGame();
setInterval(loadStatus, 30_000);
