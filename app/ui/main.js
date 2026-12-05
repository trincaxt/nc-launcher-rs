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
    const nodeText = s.endpoint?.replace(/^https?:\/\//, "") ?? "-";
    const tipText = s.tip?.toLocaleString("pt-BR") ?? "-";
    const verText = "v" + (s.apvVersion ?? "…");
    set("st-node", nodeText);
    set("st-tip", tipText);
    set("st-version", verText);
    set("lobby-node", nodeText);
    set("lobby-tip", tipText);
    set("lobby-ver", verText);
    if (s.address) {
      loggedIn = true;
      sessionAddress = s.address;
      $("login-view").style.display = "none";
      $("lobby-view").style.display = "block";
      $("btn-logout").style.display = "flex";
      $("btn-gear").style.display = "none";
      $("side-menu").classList.add("lobby-pinned");
      set("lobby-address", s.address);
      set("balance", Number(s.balance).toLocaleString("pt-BR", { maximumFractionDigits: 2 }));
      window.__currentPlanetId = s.planetId;
      window.__bridges = s.bridges ?? [];
      refreshPledgeStatus();
    }
  } catch (e) {
    set("st-node", String(e), "err");
  }
}

async function refreshPledgeStatus() {
  try {
    const p = await invoke("get_pledge_status");
    const row = $("pledge-row");
    const btn = $("btn-approve-pledge");
    const lbl = $("pledge-label");
    if (!row) return;
    if (!p.approved && p.patronAddress) {
      row.style.display = "flex";
      lbl.textContent = `Patron ${p.patronAddress.slice(0, 10)}…`;
      lbl.style.color = "var(--warn)";
      btn.style.display = "inline-block";
    } else if (p.approved) {
      row.style.display = "flex";
      lbl.textContent = "Pledge ✓";
      lbl.style.color = "var(--accent)";
      btn.style.display = "none";
    } else {
      row.style.display = "none";
    }
  } catch {
    if ($("pledge-row")) $("pledge-row").style.display = "none";
  }
}

$("btn-approve-pledge")?.addEventListener("click", async () => {
  const btn = $("btn-approve-pledge");
  btn.disabled = true;
  $("pledge-label").textContent = "Aprovando pledge…";
  try {
    await invoke("approve_pledge");
    $("pledge-label").textContent = "TX enviada — aguardando confirmação…";
  } catch (e) {
    $("pledge-label").textContent = String(e);
    $("pledge-label").style.color = "var(--error)";
  } finally {
    btn.disabled = false;
  }
});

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

function selectKeyAddress(address) {
  const clean = (s) => String(s).replace(/^0x/i, "").toLowerCase();
  const select = $("key-select");
  const opt = [...select.options].find((o) => clean(o.value) === clean(address));
  if (opt) select.value = opt.value;
}

// ---------------------------------------------------------------- import / create
let pendingKeystoreJson = null;

function showAuthPane(id) {
  for (const pane of ["login-form", "import-view", "create-view", "create-result"]) {
    const el = $(pane);
    if (el) el.classList.toggle("active", pane === id);
  }
  set("login-error", "");
  set("login-ok", "");
  set("import-error", "");
  set("create-error", "");
}

function clearImportFields() {
  pendingKeystoreJson = null;
  $("import-private-key").value = "";
  $("import-password").value = "";
  $("import-password2").value = "";
  set("file-status", "");
  $("import-password-label").textContent = "New Password";
  $("import-password").placeholder = "New Password";
}

function clearCreateFields() {
  $("create-password").value = "";
  $("create-password2").value = "";
}

$("link-forgot").onclick = () => showAuthPane("import-view");
$("link-create-login").onclick = () => showAuthPane("create-view");
$("link-create").onclick = () => showAuthPane("create-view");
$("link-import").onclick = () => showAuthPane("import-view");
$("btn-import-prev").onclick = () => {
  clearImportFields();
  showAuthPane("login-form");
};
$("btn-create-prev").onclick = () => {
  clearCreateFields();
  showAuthPane("login-form");
};

const dropzone = $("dropzone");
const fileInput = $("file-input");
dropzone.onclick = (e) => {
  if (e.target !== fileInput) fileInput.click();
};
dropzone.ondragover = (e) => {
  e.preventDefault();
  dropzone.classList.add("drag");
};
dropzone.ondragleave = () => dropzone.classList.remove("drag");
dropzone.ondrop = async (e) => {
  e.preventDefault();
  dropzone.classList.remove("drag");
  const file = e.dataTransfer.files?.[0];
  if (file) await loadKeystoreFile(file);
};
fileInput.onchange = async () => {
  const file = fileInput.files?.[0];
  if (file) await loadKeystoreFile(file);
  fileInput.value = "";
};

async function loadKeystoreFile(file) {
  set("import-error", "");
  try {
    const text = await file.text();
    const doc = JSON.parse(text);
    pendingKeystoreJson = text;
    $("import-private-key").value = "";
    $("import-password-label").textContent = "Keystore Password";
    $("import-password").placeholder = "Keystore Password";
    const addr = doc.address ? ` — ${doc.address}` : "";
    set("file-status", `keystore carregado: ${file.name}${addr}`);
  } catch {
    pendingKeystoreJson = null;
    set("file-status", "");
    set("import-error", "arquivo não é um JSON válido");
  }
}

$("import-private-key").addEventListener("input", () => {
  if ($("import-private-key").value.trim()) {
    pendingKeystoreJson = null;
    set("file-status", "");
    $("import-password-label").textContent = "New Password";
    $("import-password").placeholder = "New Password";
  }
});

$("btn-import-next").onclick = async () => {
  const btn = $("btn-import-next");
  btn.disabled = true;
  set("import-error", "");
  try {
    const password = $("import-password").value;
    const password2 = $("import-password2").value;
    if (password.length < 8) throw new Error("senha muito curta (mínimo 8 caracteres)");
    if (password !== password2) throw new Error("as senhas não conferem");

    let r;
    if (pendingKeystoreJson) {
      r = await invoke("import_keystore", { jsonContent: pendingKeystoreJson, password });
    } else {
      const privateKey = $("import-private-key").value.trim();
      if (!privateKey) throw new Error("informe a private key ou selecione o arquivo do keystore");
      r = await invoke("import_private_key", { privateKey, password });
    }

    clearImportFields();
    await loadKeys();
    selectKeyAddress(r.address);
    showAuthPane("login-form");
    set("login-ok", "Chave importada — faça login.", "error");
    $("password").focus();
  } catch (e) {
    set("import-error", String(e));
  } finally {
    btn.disabled = false;
  }
};

$("btn-create-next").onclick = async () => {
  const btn = $("btn-create-next");
  btn.disabled = true;
  set("create-error", "");
  try {
    const password = $("create-password").value;
    const password2 = $("create-password2").value;
    if (password.length < 8) throw new Error("senha muito curta (mínimo 8 caracteres)");
    if (password !== password2) throw new Error("as senhas não conferem");

    const r = await invoke("create_account", { password });
    clearCreateFields();
    $("created-address").value = r.address;
    $("created-private-key").value = r.privateKey;
    await loadKeys();
    selectKeyAddress(r.address);
    showAuthPane("create-result");
  } catch (e) {
    set("create-error", String(e));
  } finally {
    btn.disabled = false;
  }
};

$("btn-copy-private").onclick = async () => {
  const key = $("created-private-key").value;
  if (!key) return;
  try {
    await navigator.clipboard.writeText(key);
    set("btn-copy-private", "Copiado ✓");
  } catch {
    set("btn-copy-private", "Falha ao copiar");
  }
  setTimeout(() => set("btn-copy-private", "Copy private key"), 1500);
};

$("btn-create-done").onclick = () => {
  $("created-private-key").value = "";
  $("created-address").value = "";
  showAuthPane("login-form");
  set("login-ok", "Chave criada — faça login.", "error");
  $("password").focus();
};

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
    $("btn-logout").style.display = "flex";
    $("btn-gear").style.display = "none";
    $("side-menu").classList.add("lobby-pinned");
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
  $("login-view").style.display = "flex";
  $("btn-logout").style.display = "none";
  $("btn-gear").style.display = "flex";
  $("side-menu").classList.remove("lobby-pinned", "show");
  await loadStatus();
};

// ---------------------------------------------------------------- wallet
let currentPlanetId = null;
let planetBridges = {};   // targetPlanetId → bridge agent (do planeta atual)
let currentTab = "user";

function loadPlanetsForSend() {
  // paridade do TransferAssetOverlay: opção do planeta ATUAL + destinos de bridge
  const select = $("target-planet");
  select.innerHTML = "";
  const currentId = window.__currentPlanetId;
  const currentName = window.__bridges && window.__bridges.length
    ? null : null;
  const opt = document.createElement("option");
  opt.value = currentId ?? "";
  opt.textContent = currentPlanetDisplayName(currentId);
  select.appendChild(opt);
  for (const b of window.__bridges ?? []) {
    const bopt = document.createElement("option");
    bopt.value = b.targetPlanetId;
    bopt.textContent = b.targetName;
    select.appendChild(bopt);
  }
  updateInterplanetaryWarning();
  select.onchange = updateInterplanetaryWarning;
}

function currentPlanetDisplayName(planetId) {
  const names = {
    "0x000000000000": "Odin",
    "0x000000000001": "Heimdall",
    "0x000000000002": "Idun",
    "0x000000000003": "Thor",
  };
  return names[planetId] ?? planetId ?? "-";
}

function updateInterplanetaryWarning() {
  const target = $("target-planet").value;
  const inter = target !== window.__currentPlanetId;
  $("interplanetary-warn").style.display = inter ? "block" : "none";
}

// abas
$("tab-user").onclick = () => setTab("user");
$("tab-swap").onclick = () => setTab("swap");
function setTab(tab) {
  currentTab = tab;
  $("tab-user").classList.toggle("active", tab === "user");
  $("tab-swap").classList.toggle("active", tab === "swap");
  $("pane-user").style.display = tab === "user" ? "block" : "none";
  $("pane-swap").style.display = tab === "swap" ? "block" : "none";
}

// contador de memo 0/80
$("memo").addEventListener("input", () => {
  set("memo-count", `${$("memo").value.length}/80`);
});

// estimativa de WNCG ao digitar
$("swap-amount").addEventListener("input", async () => {
  const raw = $("swap-amount").value.trim();
  const amt = parseFloat(raw);
  if (!raw || isNaN(amt) || amt < 100 || amt > 100000) {
    set("swap-estimate", amt > 0 ? "fora da faixa (100–100.000 NCG)" : "—");
    return;
  }
  try {
    const r = await invoke("swap_estimate", { amount: raw });
    set("swap-estimate", `≈ ${r.wncgEstimate.toFixed(2)} WNCG (taxa ${r.fee.toFixed(2)} NCG)`);
  } catch (e) {
    set("swap-estimate", String(e), "err");
  }
});

$("btn-send").onclick = async () => {
  set("tx-status", "");
  $("btn-send").disabled = true;
  try {
    if (currentTab === "user") {
      const r = await invoke("send_ncg", {
        targetPlanetId: $("target-planet").value || window.__currentPlanetId || "0x000000000000",
        recipient: $("recipient").value.trim(),
        amount: $("amount").value.trim(),
        memo: $("memo").value.trim() || null,
      });
      set("tx-status", `TX ${r.txId.slice(0, 18)}… transmitida — aguardando confirmação…`, "warn");
    } else {
      const r = await invoke("swap_to_wncg", {
        ethAddress: $("eth-address").value.trim(),
        amount: $("swap-amount").value.trim(),
      });
      if (r.ok === false) {
        set("tx-status", r.error, "err");
        return;
      }
      set("tx-status",
        `TX ${r.txId.slice(0, 18)}… — estimativa ${r.wncgEstimate} WNCG (taxa ${r.fee})`, "warn");
    }
    $("ov-send").classList.remove("show");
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
async function refreshGameButton() {
  try {
    const s = await invoke("game_running");
    if (s.running) {
      $("btn-launch").textContent = "⏹ STOP";
      $("btn-launch").disabled = false;
      $("btn-launch").onclick = async () => {
        try {
          await invoke("game_stop");
          set("game-msg", "jogo encerrado");
          setTimeout(refreshGameButton, 500);
        } catch (e) {
          set("game-msg", String(e), "err");
        }
      };
    } else {
      $("btn-launch").textContent = "Start";
      $("btn-launch").disabled = false;
      $("btn-launch").onclick = launchGame;
    }
  } catch {
    $("btn-launch").textContent = "Start";
    $("btn-launch").disabled = false;
    $("btn-launch").onclick = launchGame;
  }
}

async function launchGame() {
  if (!loggedIn) { set("game-msg", "faça login antes de jogar", "err"); return; }
  $("btn-launch").disabled = true;
  set("game-msg", "preparando (APV do nó + args)…");
  try {
    const r = await invoke("game_launch");
    if (r.alreadyRunning) {
      set("game-msg", "o jogo já está rodando", "warn");
    } else if (r.keyTransport === "argv") {
      set("game-msg", `jogo rodando (pid ${r.pid}) — AVISO: cliente antigo, private key enviada por argv`, "warn");
    } else {
      set("game-msg", `jogo rodando (pid ${r.pid}) ✓ (chave por stdin)`, "ok");
    }
  } catch (e) {
    set("game-msg", String(e), "err");
  } finally {
    $("btn-launch").disabled = false;
    await refreshGameButton();
  }
}

listen("game://exited", async () => {
  set("game-msg", "jogo encerrado");
  await refreshGameButton();
});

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
$("menu-send").onclick = async () => {
  if (!loggedIn) { $("btn-gear").click(); return; }
  setTab("user");
  await loadPlanetsForSend();
  $("balance-hint").textContent = `(seu balance: ${$("balance").textContent} NCG)`;
  $("ov-send").classList.add("show");
};
$("menu-explorer").onclick = () => {
  const planet = sessionAddress ? "" : "";
  window.open("https://9cscan.com");
};
$("menu-discord").onclick = () => window.open("https://discord.gg/planetarium");
$("menu-settings").onclick = async () => {
  await loadNodesIntoSettings();
  await loadSettings();
  $("ov-settings").classList.add("show");
};
document.querySelectorAll(".ov-close").forEach((b) => {
  b.onclick = () => $(b.dataset.close).classList.remove("show");
});

// ---------------------------------------------------------------- Key Export QR
$("btn-export-qr")?.addEventListener("click", async () => {
  const addr = $("lobby-address").textContent.trim();
  if (!addr) return;

  await navigator.clipboard.writeText(addr).catch(() => {});

  const container = $("qr-container");
  container.style.filter = "blur(8px)";
  container.textContent = "Gerando…";
  $("ov-qr").classList.add("show");

  try {
    const svg = await invoke("export_keystore_qr", { address: addr });
    container.innerHTML = svg;
  } catch (err) {
    container.style.filter = "none";
    container.innerHTML = "";
    const msg = document.createElement("span");
    msg.style.color = "#ff5c7a";
    msg.style.fontSize = "12px";
    msg.textContent = String(err);
    container.appendChild(msg);
  }
});

$("btn-toggle-qr")?.addEventListener("click", () => {
  const container = $("qr-container");
  container.style.filter = container.style.filter === "none" ? "blur(8px)" : "none";
});

// ---------------------------------------------------------------- settings
function applyTheme(theme) {
  document.body.classList.toggle("theme-community", theme === "community");
}

async function loadSettings() {
  try {
    const s = await invoke("get_settings");
    $("set-language").value = s.language || "en";
    $("set-tray").checked = !!s.keepOnTray;
    const theme = s.theme || "official";
    if ($("set-theme")) $("set-theme").value = theme;
    applyTheme(theme);
    set("launcher-version", s.launcherVersion);
  } catch (e) {
    console.error("get_settings:", e);
  }
}

$("set-theme")?.addEventListener("change", () => {
  applyTheme($("set-theme").value);
});

$("btn-save-settings").onclick = async () => {
  try {
    const theme = $("set-theme")?.value || "official";
    applyTheme(theme);
    await invoke("save_settings", {
      language: $("set-language").value,
      keepOnTray: $("set-tray").checked,
      theme,
    });
    set("launcher-version", $("launcher-version").textContent + " — salvo ✓");
  } catch (e) {
    console.error("save_settings:", e);
  }
};

document.querySelectorAll(".adv").forEach((b) => {
  b.onclick = async () => {
    try {
      await invoke("open_path", { kind: b.dataset.open });
    } catch (e) {
      console.error("open_path:", e);
    }
  };
});

// Manual Player Update — mesmo fluxo do game update com barra própria
$("btn-manual-update").onclick = async () => {
  $("btn-manual-update").disabled = true;
  $("set-dl-progress").style.display = "block";
  set("set-update-status", "baixando…");
  try {
    await invoke("game_update");
    set("set-update-status", "instalado ✓", "ok");
    await loadGame();
  } catch (e) {
    set("set-update-status", String(e), "err");
  } finally {
    $("btn-manual-update").disabled = false;
    setTimeout(() => { $("set-dl-progress").style.display = "none"; }, 1500);
  }
};

listen("game://progress", (event) => {
  const p = event.payload;
  if (p.percent !== undefined) {
    $("set-dl-bar").style.width = `${p.percent}%`;
    set("set-update-status", `${p.percent}% (${(p.transferred / 1e9).toFixed(2)} GB)`);
  }
});

// ---------------------------------------------------------------- boot
loadSettings();
loadPlanets();
loadKeys();
loadStatus();
loadGame();
refreshGameButton();
setInterval(loadStatus, 30_000);
