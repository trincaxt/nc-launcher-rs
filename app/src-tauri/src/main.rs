//! Shell Tauri 2 do nc-launcher-rs — comandos tipados sobre nc-core/nc-wallet/nc-game.
//! Sessão em memória (chave desbloqueada), eventos de progresso para a UI.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Mutex;

use anyhow::{bail, Result};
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
    let bytes = keystore::unlock_key(path, &password)
        .map_err(|e| if e.to_string().contains("MAC") { "senha incorreta".to_string() } else { e.to_string() })?;
    let key = SigningKey::from_slice(&bytes).map_err(|e| e.to_string())?;
    let addr20 = address::derive_address(&key);
    let (endpoint, _) = nodes::current_endpoint().await.map_err(|e| e.to_string())?;

    *state.session.lock().unwrap() = Some(Session { key, address20: addr20, endpoint: endpoint.clone() });
    Ok(json!({
        "address": address::checksummed(&hex::encode(addr20), None).map_err(|e| e.to_string())?,
        "endpoint": endpoint,
    }))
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
    let amount_f: f64 = amount.trim().parse().map_err(|_| "amount inválido")?;
    if amount_f < nc_wallet::BRIDGE_MIN || amount_f > nc_wallet::BRIDGE_MAX {
        return Ok(json!({
            "ok": false,
            "error": format!(
                "swap fora da faixa: mínimo {} NCG, máximo {} NCG",
                nc_wallet::BRIDGE_MIN, nc_wallet::BRIDGE_MAX
            ),
        }));
    }
    let fee = nc_wallet::swap_fee(amount_f);
    let wncg = nc_wallet::ncg_to_wncg(amount_f);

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
    // já rodando? (kill 0 verifica sem matar)
    {
        let guard = state.game_pid.lock().unwrap();
        if let Some(pid) = guard.as_ref() {
            if unsafe { libc::kill(*pid as i32, 0) == 0 } {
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

    let ctx = nc_game::GameLaunchContext {
        private_key_hex: hex::encode(session.key.to_bytes()),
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
    let args = nc_game::build_launch_args(&ctx);
    // nunca logar os args (têm a private key)
    let mut child = nc_game::launch(nc_game::Channel::Main, &args)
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
    Ok(json!({ "pid": pid }))
}

/// `game stop` — encerra o processo do jogo (SIGTERM).
#[tauri::command]
fn game_stop(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let guard = state.game_pid.lock().unwrap();
    if let Some(pid) = guard.as_ref() {
        unsafe {
            libc::kill(*pid as i32, libc::SIGTERM);
        }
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
        .map(|pid| unsafe { libc::kill(*pid as i32, 0) == 0 })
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

fn main() {
    tauri::Builder::default()
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            list_nodes,
            select_node,
            list_keys,
            login,
            logout,
            get_status,
            send_ncg,
            game_check,
            game_update,
            game_launch,
            game_stop,
            game_running,
            swap_to_wncg,
        ])
        .on_window_event(|_window, _event| {})
        .run(tauri::generate_context!())
        .expect("falha ao iniciar o nc-launcher-rs");
}
