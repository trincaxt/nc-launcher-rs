//! Shell Tauri 2 do nc-launcher-rs — comandos tipados sobre nc-core/nc-wallet/nc-game.
//! Sessão em memória (chave desbloqueada), eventos de progresso para a UI.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Mutex;

use anyhow::Result;
use k256::ecdsa::SigningKey;
use serde_json::json;
use tauri::{Emitter, Manager, State};

use nc_core::{address, config as core_config, graphql, keystore, nodes};

#[derive(Clone)]
struct Session {
    key: SigningKey,
    address20: [u8; 20],
    endpoint: String,
}

struct AppState {
    session: Mutex<Option<Session>>,
    /// PID do jogo vivo — uma instância por vez (o usuário pediu: PLAY abre,
    /// vira STOP, e re-habilita só quando o jogo fechar).
    game_pid: Mutex<Option<u32>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self { session: Mutex::new(None), game_pid: Mutex::new(None) }
    }
}

fn session_of(state: &State<'_, AppState>) -> Result<Session, String> {
    state
        .session
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| "Not authenticated — desbloqueie uma chave primeiro".to_string())
}

fn same_key_address(a: &str, b: &str) -> bool {
    fn clean(s: &str) -> &str {
        let s = s.trim();
        s.strip_prefix("0x")
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s)
    }
    clean(a).eq_ignore_ascii_case(clean(b))
}

async fn current_client() -> Result<(graphql::GraphQLClient, String), String> {
    let (endpoint, _chain) = nodes::current_endpoint()
        .await
        .map_err(|e| e.to_string())?;
    let client = graphql::GraphQLClient::new(&endpoint).map_err(|e| e.to_string())?;
    Ok((client, endpoint))
}

// ---------------------------------------------------------------------
// nós
// ---------------------------------------------------------------------

#[tauri::command]
async fn list_nodes() -> Result<serde_json::Value, String> {
    let config = core_config::load();
    let selected = config.selected_endpoint;
    let health = nodes::health_check_all().await;
    let best_by_chain: std::collections::HashMap<i32, i64> = health
        .iter()
        .filter(|h| h.ok)
        .fold(std::collections::HashMap::new(), |mut acc, h| {
            let tip = h.tip.unwrap_or(0);
            acc.entry(h.entry.chain_id)
                .and_modify(|best| if tip > *best { *best = tip })
                .or_insert(tip);
            acc
        });
    let list: Vec<serde_json::Value> = health
        .iter()
        .map(|h| {
            let mut v = nodes::health_to_json(h, selected.as_deref());
            if let (Some(tip), Some(best)) = (h.tip, best_by_chain.get(&h.entry.chain_id)) {
                v["stale"] = json!(best - tip > nodes::STALE_TOLERANCE_BLOCKS);
            } else {
                v["stale"] = json!(false);
            }
            v
        })
        .collect();
    Ok(json!({ "nodes": list }))
}

#[tauri::command]
async fn select_node(endpoint: String) -> Result<serde_json::Value, String> {
    let entry = core_config::select_node(&endpoint).map_err(|e| e.to_string())?;
    Ok(json!({ "selected": entry.endpoint }))
}

// ---------------------------------------------------------------------
// keys / sessão
// ---------------------------------------------------------------------

#[tauri::command]
fn list_keys() -> Result<serde_json::Value, String> {
    let keys: Vec<serde_json::Value> = keystore::list_keys()
        .into_iter()
        .map(|(addr, path)| json!({ "address": addr, "path": path.display().to_string() }))
        .collect();
    Ok(json!({ "keys": keys }))
}

#[tauri::command]
async fn login(state: State<'_, AppState>, key_address: String, password: String) -> Result<serde_json::Value, String> {
    let keys = keystore::list_keys();
    let (_, path) = keys
        .iter()
        .find(|(addr, _)| addr.eq_ignore_ascii_case(&key_address))
        .ok_or_else(|| format!("chave não encontrada: {key_address}"))?;
    // KDF é CPU-bound: nunca na thread da UI/runtime async
    let path = path.clone();
    let password = zeroize::Zeroizing::new(password);
    let bytes = tokio::task::spawn_blocking(move || keystore::unlock_key(&path, password.as_str()))
        .await
        .map_err(|e| format!("unlock task falhou: {e}"))?
        .map_err(|e| if e.to_string().contains("MAC") { "senha incorreta".to_string() } else { e.to_string() })?;
    let bytes = zeroize::Zeroizing::new(bytes);
    let key = SigningKey::from_slice(&bytes[..]).map_err(|e| e.to_string())?;
    let addr20 = address::derive_address(&key);
    let (endpoint, _) = nodes::current_endpoint().await.map_err(|e| e.to_string())?;

    *state.session.lock().unwrap() = Some(Session { key, address20: addr20, endpoint: endpoint.clone() });
    Ok(json!({
        "address": address::checksummed(&hex::encode(addr20), None).map_err(|e| e.to_string())?,
        "endpoint": endpoint,
    }))
}

/// Cria uma carteira nova e devolve a private key uma única vez para a UI.
#[tauri::command]
async fn create_account(password: String) -> Result<serde_json::Value, String> {
    let password = zeroize::Zeroizing::new(password);
    let (address, path, private_key) = tokio::task::spawn_blocking(move || {
        keystore::create_key_with_private(password.as_str(), &keystore::KdfParams::default())
    })
    .await
    .map_err(|e| format!("create task falhou: {e}"))?
    .map_err(|e| e.to_string())?;
    let private_key = zeroize::Zeroizing::new(private_key);
    Ok(json!({
        "address": address,
        "privateKey": private_key.as_str(),
        "path": path.display().to_string(),
    }))
}

/// Importa uma private key hex, cifra com a senha local e grava no keystore.
#[tauri::command]
async fn import_private_key(
    private_key: String,
    password: String,
) -> Result<serde_json::Value, String> {
    let private_key = zeroize::Zeroizing::new(private_key);
    let password = zeroize::Zeroizing::new(password);
    let (address, path) = tokio::task::spawn_blocking(
        move || -> Result<(String, std::path::PathBuf), String> {
            let raw = private_key.trim();
            let raw = raw
                .strip_prefix("0x")
                .or_else(|| raw.strip_prefix("0X"))
                .unwrap_or(raw);
            if raw.len() != 64 || !raw.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err("private key deve ter 32 bytes (64 hex)".into());
            }
            let mut key_bytes = zeroize::Zeroizing::new([0u8; 32]);
            hex::decode_to_slice(raw, &mut key_bytes[..])
                .map_err(|_| "private key hex inválida".to_string())?;
            let key = SigningKey::from_slice(&key_bytes[..]).map_err(|e| e.to_string())?;
            let addr20 = address::derive_address(&key);
            let addr =
                address::checksummed(&hex::encode(addr20), None).map_err(|e| e.to_string())?;
            // "Forgot password?" substitui o keystore antigo do mesmo endereço
            let old_paths: Vec<std::path::PathBuf> = keystore::list_keys()
                .into_iter()
                .filter(|(a, _)| same_key_address(a, &addr))
                .map(|(_, p)| p)
                .collect();
            let path = keystore::save_key(
                &key_bytes,
                password.as_str(),
                &keystore::KdfParams::default(),
            )
            .map_err(|e| e.to_string())?;
            for old in old_paths {
                if old != path {
                    let _ = std::fs::remove_file(old);
                }
            }
            Ok((addr, path))
        },
    )
    .await
    .map_err(|e| format!("import task falhou: {e}"))??;
    Ok(json!({ "address": address, "path": path.display().to_string() }))
}

/// Importa um keystore Web3 v3 (JSON/QR): valida schema, senha e tetos de KDF
/// antes de gravar em `keystore_dir()`.
#[tauri::command]
async fn import_keystore(
    json_content: String,
    password: String,
) -> Result<serde_json::Value, String> {
    let json_content = zeroize::Zeroizing::new(json_content);
    let password = zeroize::Zeroizing::new(password);
    let (address, path) = tokio::task::spawn_blocking(
        move || -> Result<(String, std::path::PathBuf), String> {
            if !keystore::validate_keystore_json(json_content.as_str()) {
                return Err("arquivo não é um keystore Web3 v3 válido".into());
            }
            let key_bytes = zeroize::Zeroizing::new(
                keystore::decrypt_keystore_bytes(json_content.as_str(), password.as_str())
                    .map_err(|e| e.to_string())?,
            );
            let key = SigningKey::from_slice(&key_bytes[..]).map_err(|e| e.to_string())?;
            let derived = hex::encode(address::derive_address(&key));
            let doc: serde_json::Value =
                serde_json::from_str(json_content.as_str()).map_err(|e| e.to_string())?;
            let declared = doc
                .get("address")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let declared = declared
                .strip_prefix("0x")
                .or_else(|| declared.strip_prefix("0X"))
                .unwrap_or(declared);
            if !declared.eq_ignore_ascii_case(&derived) {
                return Err("address do keystore não confere com a chave".into());
            }
            let addr =
                address::checksummed(&derived, None).map_err(|e| e.to_string())?;
            let old_paths: Vec<std::path::PathBuf> = keystore::list_keys()
                .into_iter()
                .filter(|(a, _)| same_key_address(a, &addr))
                .map(|(_, p)| p)
                .collect();
            let (_addr, path) = keystore::import_keystore_json(json_content.as_str())
                .map_err(|e| e.to_string())?;
            for old in old_paths {
                if old != path {
                    let _ = std::fs::remove_file(old);
                }
            }
            Ok((addr, path))
        },
    )
    .await
    .map_err(|e| format!("import task falhou: {e}"))??;
    Ok(json!({ "address": address, "path": path.display().to_string() }))
}

#[tauri::command]
fn logout(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    *state.session.lock().unwrap() = None;
    Ok(json!({ "loggedOut": true }))
}

// ---------------------------------------------------------------------
// wallet
// ---------------------------------------------------------------------

#[tauri::command]
async fn get_status(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let (client, endpoint) = current_client().await?;
    let tip = client.get_tip().await.map_err(|e| e.to_string())?;
    let session = state.session.lock().unwrap().clone();
    let (address, nonce) = match &session {
        Some(s) => {
            let addr = address::checksummed(&hex::encode(s.address20), None)
                .map_err(|e| e.to_string())?;
            let nonce = client
                .get_next_nonce(&hex::encode(s.address20))
                .await
                .unwrap_or(0);
            (json!(addr), json!(nonce))
        }
        None => (serde_json::Value::Null, json!(0)),
    };
    let balance = match &session {
        Some(s) => {
            let addr = format!("0x{}", hex::encode(s.address20));
            nc_wallet::get_balance(&client, &addr)
                .await
                .unwrap_or_else(|_| "0".into())
        }
        None => "0".into(),
    };
    // versão do APV do nó (a linha "version: v200510" do rodapé do oficial)
    let apv_version: serde_json::Value = match nodes::find_selected_node().await.ok().flatten() {
        Some(node) => match nc_game::fetch_full_apv(&node.gql_endpoint).await {
            Ok(full) => json!(format!("v{}", full.split('/').next().unwrap_or("?"))),
            Err(_) => json!(null),
        },
        None => json!(null),
    };
    // planeta atual + bridges (para o Send NCG rotear interplanetário)
    let (planet_id, bridges) = match nodes::find_selected_node().await.ok().flatten() {
        Some(node) => {
            let bridges: Vec<serde_json::Value> = node
                .bridges
                .iter()
                .map(|(target, pair)| {
                    json!({
                        "targetPlanetId": target,
                        "targetName": planet_name(target),
                        "agent": pair.agent,
                    })
                })
                .collect();
            (json!(node.planet_id), json!(bridges))
        }
        _ => (json!(null), json!([])),
    };
    Ok(json!({
        "tip": tip,
        "endpoint": endpoint,
        "address": address,
        "nonce": nonce,
        "balance": balance,
        "apvVersion": apv_version,
        "planetId": planet_id,
        "bridges": bridges,
    }))
}

#[tauri::command]
async fn send_ncg(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    target_planet_id: String,
    recipient: String,
    amount: String,
    memo: Option<String>,
) -> Result<serde_json::Value, String> {
    let session = session_of(&state)?;
    let node = nodes::find_selected_node()
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "nenhum nó selecionado".to_string())?;
    let client = graphql::GraphQLClient::new(&session.endpoint).map_err(|e| e.to_string())?;

    // roteamento do transfer.tsx: mesmo planeta = direto; outro planeta =
    // transferAsset para o bridge agent com memo = destinatário final
    let (final_recipient, final_memo, tx_id) = nc_wallet::transfer_validated(
        &client,
        &session.key,
        &node.planet_id,
        &node.bridges,
        &target_planet_id,
        &recipient,
        &amount,
        memo.as_deref(),
    )
    .await
    .map_err(|e| e.to_string())?;

    // confirma em background com eventos para a UI
    let app2 = app.clone();
    let tx2 = tx_id.clone();
    let routed = json!({ "finalRecipient": final_recipient, "finalMemo": final_memo });
    tokio::spawn(async move {
        let _ = app2.emit("tx://progress", json!({ "txId": tx2, "stage": "staged", "routed": routed }));
        match nc_wallet::confirm(&client, &tx2, Some(180)).await {
            Ok(outcome) => {
                let _ = app2.emit("tx://progress", json!({ "txId": tx2, "stage": outcome_marker(&outcome), "outcome": outcome_json(&outcome) }));
            }
            Err(e) => {
                let _ = app2.emit("tx://progress", json!({ "txId": tx2, "stage": "error", "error": e.to_string() }));
            }
        }
    });
    Ok(json!({ "txId": tx_id }))
}

#[tauri::command]
async fn swap_to_wncg(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    eth_address: String,
    amount: String,
) -> Result<serde_json::Value, String> {
    let session = session_of(&state)?;
    let client = graphql::GraphQLClient::new(&session.endpoint).map_err(|e| e.to_string())?;

    // validações do swap.tsx: ETH address (EIP-55) + faixa 100..100000
    if !nc_wallet::verify_eth_address(&eth_address) {
        return Ok(json!({ "ok": false, "error": "Endereço ETH inválido (checksum)" }));
    }
    let amount = match nc_wallet::NcgAmount::parse(&amount) {
        Ok(a) => a,
        Err(_) => {
            return Ok(json!({ "ok": false, "error": "valor inválido (use decimal, ex.: 1.5)" }))
        }
    };
    if !amount.in_swap_range() {
        return Ok(json!({
            "ok": false,
            "error": format!(
                "swap fora da faixa: mínimo {} NCG, máximo {} NCG",
                nc_wallet::BRIDGE_MIN, nc_wallet::BRIDGE_MAX
            ),
        }));
    }
    let fee = nc_wallet::swap_fee(amount).as_f64();
    let wncg = nc_wallet::ncg_to_wncg(amount).as_f64();
    let amount = amount.to_decimal_string();

    let tx_id = nc_wallet::swap_to_wncg(&client, &session.key, None, &amount, &eth_address)
        .await
        .map_err(|e| e.to_string())?;

    let app2 = app.clone();
    let tx2 = tx_id.clone();
    tokio::spawn(async move {
        match nc_wallet::confirm(&client, &tx2, Some(180)).await {
            Ok(outcome) => {
                let _ = app2.emit(
                    "tx://progress",
                    json!({ "txId": tx2, "stage": outcome_marker(&outcome), "outcome": outcome_json(&outcome) }),
                );
            }
            Err(e) => {
                let _ = app2.emit("tx://progress", json!({ "txId": tx2, "stage": "error", "error": e.to_string() }));
            }
        }
    });
    Ok(json!({
        "txId": tx_id,
        "fee": (fee * 100.0).round() / 100.0,
        "wncgEstimate": wncg,
    }))
}

#[tauri::command]
fn swap_estimate(amount: String) -> Result<serde_json::Value, String> {
    let amount = nc_wallet::NcgAmount::parse(&amount).map_err(|e| e.to_string())?;
    if !amount.in_swap_range() {
        return Err(format!(
            "swap fora da faixa: mínimo {} NCG, máximo {} NCG",
            nc_wallet::BRIDGE_MIN,
            nc_wallet::BRIDGE_MAX
        ));
    }
    let fee = nc_wallet::swap_fee(amount).as_f64();
    let wncg = nc_wallet::ncg_to_wncg(amount).as_f64();
    Ok(json!({
        "fee": (fee * 100.0).round() / 100.0,
        "wncgEstimate": wncg,
    }))
}

#[tauri::command]
async fn get_pledge_status(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let session = session_of(&state)?;
    let (client, _) = current_client().await?;
    let addr = format!("0x{}", hex::encode(session.address20));
    let status = nc_wallet::get_pledge_status(&client, &addr)
        .await
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "approved": status.approved,
        "patronAddress": status.patron_address,
    }))
}

#[tauri::command]
async fn approve_pledge(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    let session = session_of(&state)?;
    let (client, _) = current_client().await?;
    let addr = format!("0x{}", hex::encode(session.address20));
    let status = nc_wallet::get_pledge_status(&client, &addr)
        .await
        .map_err(|e| e.to_string())?;
    if status.approved {
        return Ok(json!({ "alreadyApproved": true }));
    }
    let patron = status
        .patron_address
        .ok_or_else(|| "Nenhum patron encontrado para este endereço.".to_string())?;
    let tx_id = nc_wallet::approve_pledge(&client, &session.key, &patron)
        .await
        .map_err(|e| e.to_string())?;
    let tx_id_bg = tx_id.clone();
    tokio::spawn(async move {
        match nc_wallet::confirm(&client, &tx_id_bg, Some(120)).await {
            Ok(outcome) => {
                let _ = app.emit(
                    "tx://progress",
                    json!({ "txId": tx_id_bg, "stage": outcome_marker(&outcome), "outcome": outcome_json(&outcome) }),
                );
            }
            Err(e) => {
                let _ = app.emit("tx://progress", json!({ "txId": tx_id_bg, "stage": "error", "error": e.to_string() }));
            }
        }
    });
    Ok(json!({ "txId": tx_id, "patronAddress": patron }))
}

fn outcome_marker(o: &nc_wallet::TxOutcome) -> &'static str {
    match o {
        nc_wallet::TxOutcome::Success { .. } => "success",
        nc_wallet::TxOutcome::Failure { .. } => "failure",
        nc_wallet::TxOutcome::Timeout { .. } => "timeout",
    }
}

fn outcome_json(o: &nc_wallet::TxOutcome) -> serde_json::Value {
    match o {
        nc_wallet::TxOutcome::Success { block_index, .. }
        | nc_wallet::TxOutcome::Failure { block_index, .. }
        | nc_wallet::TxOutcome::Timeout { block_index, .. } => json!({ "blockIndex": block_index }),
    }
}

// ---------------------------------------------------------------------
// game
// ---------------------------------------------------------------------

#[tauri::command]
async fn game_check() -> Result<serde_json::Value, String> {
    let manifest = nc_game::fetch_latest(nc_game::Channel::Main, None)
        .await
        .map_err(|e| e.to_string())?;
    let local = nc_game::read_local_version(nc_game::Channel::Main)
        .map_err(|e| e.to_string())?;
    let local_v = local.as_ref().map(|v| v.version).unwrap_or(0);
    let linux = manifest.linux_file().cloned();
    Ok(json!({
        "remote": manifest.version,
        "local": local_v,
        "updateAvailable": manifest.version > local_v,
        "sizeGb": linux.as_ref().map(|f| (f.size as f64 / 1e9 * 10.0).round() / 10.0),
        "timestamp": manifest.timestamp,
    }))
}

#[tauri::command]
async fn game_update(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    let app2 = app.clone();
    let handle = std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
        rt.block_on(async {
            let result = nc_game::update_player(nc_game::Channel::Main, None, &|transferred, total| {
                let _ = app2.emit(
                    "game://progress",
                    json!({
                        "transferred": transferred,
                        "total": total,
                        "percent": if total > 0 { transferred * 100 / total } else { 0 },
                    }),
                );
            })
            .await;
            let _ = app2.emit(
                "game://progress",
                json!({ "done": result.is_ok(), "version": result.as_ref().ok().copied() }),
            );
            result.map_err(|e| e.to_string())
        })
    });
    let version = handle.join().map_err(|_| "thread do download morreu".to_string())?.map_err(|e| e.to_string())?;
    Ok(json!({ "version": version }))
}

/// Launch do jogo com os args EXATOS de `game.ts startGame`: a private key,
/// rpc-client no nó selecionado (host do gql + porta do grpc PAREADO),
/// planet-id, genesis-uri do planeta, APV completo e registry URL.
/// UMA instância por vez: se o jogo já está rodando devolve erro (a UI mostra
/// STOP no lugar de PLAY).
#[tauri::command]
async fn game_launch(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<serde_json::Value, String> {
    // já rodando? (checa o PID sem matar)
    {
        let guard = state.game_pid.lock().unwrap();
        if let Some(pid) = guard.as_ref() {
            if is_pid_running(*pid) {
                return Ok(json!({ "alreadyRunning": true }));
            }
        }
    }

    let session = session_of(&state)?;
    let node = nodes::find_selected_node()
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "nenhum nó selecionado".to_string())?;
    let app_protocol_version = nc_game::fetch_full_apv(&node.gql_endpoint)
        .await
        .map_err(|e| e.to_string())?;

    let mut key = zeroize::Zeroizing::new([0u8; 32]);
    key.copy_from_slice(session.key.to_bytes().as_slice());
    let ctx = nc_game::GameLaunchContext {
        private_key: key,
        planet_id: node.planet_id.clone(),
        rpc_server_host: nc_game::url_host(&node.gql_endpoint).map_err(|e| e.to_string())?,
        rpc_server_port: nc_game::grpc_port(&node.grpc_endpoint).map_err(|e| e.to_string())?,
        genesis_block_path: node
            .genesis_uri
            .clone()
            .unwrap_or_else(|| "https://release.nine-chronicles.com/genesis-block-9c-main".into()),
        app_protocol_version,
        planet_registry_url: nc_core::manifest::REGISTRY_URL.to_string(),
        language: "en".to_string(),
    };
    let channel = nc_game::Channel::Main;
    let supports_stdin = nc_game::client_supports_stdin_key(channel);
    let (args, key_transport) = if supports_stdin {
        (nc_game::build_launch_args(&ctx), "stdin")
    } else {
        let key_hex = zeroize::Zeroizing::new(hex::encode(&ctx.private_key[..]));
        (nc_game::build_legacy_launch_args(&ctx, key_hex.as_str()), "argv")
    };
    // nunca logar os args: no fallback eles contêm a private key
    let mut child = nc_game::launch(
        channel,
        &args,
        if supports_stdin { Some(&ctx.private_key[..]) } else { None },
    )
    .await
    .map_err(|e| e.to_string())?;
    let Some(pid) = child.id() else {
        return Err("jogo não devolveu pid".to_string());
    };
    *state.game_pid.lock().unwrap() = Some(pid);

    // watcher: quando o processo sai, limpa o estado e avisa a UI re-habilitar
    // o botão de PLAY (o Child é consumido pelo wait)
    let app2 = app.clone();
    tokio::spawn(async move {
        let code = match child.wait().await {
            Ok(status) => status.code().unwrap_or(-1),
            Err(_) => -1,
        };
        // limpa o slot e re-habilita o PLAY na UI
        *app2.state::<AppState>().game_pid.lock().unwrap() = None;
        let _ = app2.emit("game://exited", json!({ "code": code }));
    });
    Ok(json!({ "pid": pid, "keyTransport": key_transport }))
}

/// `game stop` — encerra o processo do jogo (SIGTERM no Unix, TerminateProcess no Windows).
#[cfg(unix)]
fn kill_pid(pid: u32) {
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
}

#[cfg(windows)]
fn kill_pid(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !handle.is_null() {
            TerminateProcess(handle, 1);
            CloseHandle(handle);
        }
    }
}

/// Processo vivo? (Unix: `kill(pid, 0)`, incluindo EPERM; Windows: GetExitCodeProcess).
#[cfg(unix)]
fn is_pid_running(pid: u32) -> bool {
    let rc = unsafe { libc::kill(pid as i32, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
fn is_pid_running(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    const STILL_ACTIVE: u32 = 259;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE
    }
}

#[tauri::command]
fn game_stop(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let mut guard = state.game_pid.lock().unwrap();
    if let Some(pid) = guard.take() {
        kill_pid(pid);
        let _ = app.emit("game://exited", json!({ "pid": pid }));
        return Ok(json!({ "stopped": true, "pid": pid }));
    }
    Ok(json!({ "stopped": false }))
}

/// Estado do jogo para a UI (PLAY vs STOP).
#[tauri::command]
fn game_running(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let guard = state.game_pid.lock().unwrap();
    let running = guard
        .as_ref()
        .map(|pid| is_pid_running(*pid))
        .unwrap_or(false);
    Ok(json!({ "running": running }))
}

/// Nomes conhecidos de planeta (ids do registry, cf. transfer.ts handleDetailView).
fn planet_name(planet_id: &str) -> &'static str {
    match planet_id {
        "0x000000000000" => "Odin",
        "0x000000000001" => "Heimdall",
        "0x000000000002" => "Idun",
        "0x000000000003" => "Thor",
        _ => "Planet",
    }
}

// ---------------------------------------------------------------------
// settings (Language / Keep on tray) + Advanced links do Settings original
// ---------------------------------------------------------------------

#[tauri::command]
fn get_settings() -> Result<serde_json::Value, String> {
    let config = core_config::load();
    Ok(json!({
        "language": config.language.unwrap_or_else(|| "en".into()),
        "keepOnTray": config.keep_on_tray,
        "theme": config.theme.unwrap_or_else(|| "official".into()),
        "launcherVersion": env!("CARGO_PKG_VERSION"),
    }))
}

#[tauri::command]
fn save_settings(
    language: String,
    keep_on_tray: bool,
    theme: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut config = core_config::load();
    config.language = Some(language);
    config.keep_on_tray = keep_on_tray;
    if let Some(t) = theme {
        config.theme = Some(t);
    }
    core_config::save(&config).map_err(|e| e.to_string())?;
    Ok(json!({ "saved": true }))
}

#[tauri::command]
fn open_path(kind: String) -> Result<serde_json::Value, String> {
    use std::process::Command;
    let (target, is_dir) = match kind.as_str() {
        "logs" => (core_config::config_dir().join("nc-launcher-rs").join("logs"), true),
        "keystore" => (keystore::keystore_dir(), true),
        "config" => (core_config::config_path(), false),
        other => return Err(format!("caminho desconhecido: {other}")),
    };
    if is_dir {
        std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    } else if !target.exists() {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&target, "").map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "windows")]
    let open_res = Command::new("explorer").arg(&target).spawn();
    #[cfg(target_os = "macos")]
    let open_res = Command::new("open").arg(&target).spawn();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let open_res = Command::new("xdg-open").arg(&target).spawn();
    open_res.map_err(|e| format!("falha ao abrir caminho: {e}"))?;
    Ok(json!({ "opened": target.display().to_string() }))
}

/// `Manual Player Update` do Settings original: força o game update.
#[tauri::command]
async fn manual_player_update(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    game_update(app).await
}

/// Exporta o JSON Web3 v3 criptografado do keystore selecionado como QR Code SVG
/// (mesmo formato do modal Key Export do 9c-launcher oficial para importar no 9c M).
#[tauri::command]
fn export_keystore_qr(address: String) -> Result<String, String> {
    let clean_addr = address
        .trim()
        .strip_prefix("0x")
        .or_else(|| address.trim().strip_prefix("0X"))
        .unwrap_or(address.trim());
    if clean_addr.len() != 40 || !clean_addr.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Endereço inválido para Key Export.".into());
    }
    let keys = keystore::list_keys();
    let found_path = keys
        .into_iter()
        .find(|(addr, _)| {
            let a = addr.trim();
            let a_clean = a.strip_prefix("0x").or_else(|| a.strip_prefix("0X")).unwrap_or(a);
            a_clean.eq_ignore_ascii_case(clean_addr)
        })
        .map(|(_, path)| path);

    let path = match found_path {
        Some(p) => p,
        None => return Err(format!("Arquivo keystore não encontrado para 0x{clean_addr}.")),
    };

    let content = std::fs::read_to_string(&path)
        .map_err(|e| format!("Erro ao ler keystore: {e}"))?;
    if !keystore::validate_keystore_json(&content) {
        return Err("Arquivo keystore inválido (esperado Web3 Secret Storage v3).".into());
    }

    let code = qrcode::QrCode::new(content.trim().as_bytes())
        .map_err(|e| format!("Erro ao gerar QR: {e}"))?;
    let svg_xml = code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(240, 240)
        .dark_color(qrcode::render::svg::Color("#000000"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build();
    Ok(svg_xml)
}

pub fn append_log(line: &str) {
    let dir = core_config::config_dir().join("nc-launcher-rs").join("logs");
    let _ = std::fs::create_dir_all(&dir);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("launcher.log"))
        .and_then(|mut f| std::io::Write::write_all(&mut f, format!("[{ts}] {line}
").as_bytes()));
}

/// Linux: tira /proc/<pid>/{maps,mem,environ} do alcance de outros processos
/// do mesmo UID. Custo: sem core dump nem gdb sem root.
#[cfg(target_os = "linux")]
fn harden_process() {
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
    }
}

#[cfg(not(target_os = "linux"))]
fn harden_process() {}

fn main() {
    harden_process();
    tauri::Builder::default()
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            list_nodes,
            select_node,
            list_keys,
            login,
            create_account,
            import_private_key,
            import_keystore,
            logout,
            get_status,
            send_ncg,
            game_check,
            game_update,
            game_launch,
            game_stop,
            game_running,
            swap_to_wncg,
            swap_estimate,
            get_pledge_status,
            approve_pledge,
            get_settings,
            save_settings,
            open_path,
            manual_player_update,
            export_keystore_qr,
        ])
        .on_window_event(|window, event| {
            // "Keep launcher on tray when closed": esconder em vez de fechar
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if core_config::load().keep_on_tray {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .setup(|app| {
            // tray: ícone + menu (Abrir / Sair) — fechar só pelo Sair da tray
            use tauri::menu::{Menu, MenuItem};
            use tauri::tray::TrayIconBuilder;
            let open = MenuItem::with_id(app, "open", "Abrir", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Sair", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            // Use the game character icon explicitly; default_window_icon()
            // can fall back to the generic Tauri icon in some bundles.
            let tray_icon = tauri::image::Image::from_bytes(include_bytes!(
                "../icons/128x128.png"
            ))?;
            if let Some(window) = app.get_webview_window("main") {
                let window_icon = tauri::image::Image::from_bytes(include_bytes!(
                    "../icons/icon.png"
                ))?;
                window.set_icon(window_icon)?;
            }
            TrayIconBuilder::with_id("main-tray")
                .icon(tray_icon)
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => {
                        if let Some(win) = app.get_webview_window("main") {
                            let _ = win.show();
                            let _ = win.set_focus();
                        }
                    }
                    "quit" => {
                        append_log("sair pela tray");
                        app.exit(0);
                    }
                    _ => {}
                })
                .build(app)?;
            append_log("launcher iniciado");
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("falha ao iniciar o nc-launcher-rs");
}

#[cfg(test)]
mod tests {
    #[test]
    fn icons_decode() {
        let tray = tauri::image::Image::from_bytes(include_bytes!("../icons/128x128.png"))
            .unwrap();
        assert_eq!(tray.width(), 128);
        assert_eq!(tray.height(), 128);

        let window = tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png"))
            .unwrap();
        assert_eq!(window.width(), 512);
        assert_eq!(window.height(), 512);
    }
}
