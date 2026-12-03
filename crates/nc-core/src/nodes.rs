//! Seletor de nós — o equivalente do dropdown de nodes que o launcher original
//! resolve no `nodeSelector.ts` + `useNodeHealth.ts`: lista os nós do manifest
//! (Odin tem 3, Heimdall 2...) **mais os customizados do config** (ex.: um
//! headless local), faz health probe (tip + latência) e oferece failover
//! ordenado: selecionado → mesmo planeta → resto.

use anyhow::Result;
use serde_json::json;
use std::time::{Duration, Instant};

use crate::config::{self, LauncherConfig, NodeEntry};
use crate::graphql::GraphQLClient;
use crate::manifest;

const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
/// `RpcStaleBlockTolerance` do ecossistema: um nó com tip atrasado vs o melhor
/// conhecido é considerado stale no health report.
pub const STALE_TOLERANCE_BLOCKS: i64 = 20;

#[derive(Debug, Clone)]
pub struct NodeHealth {
    pub entry: NodeEntry,
    pub ok: bool,
    pub tip: Option<i64>,
    pub latency_ms: Option<u128>,
    pub error: Option<String>,
}

/// Todos os nós conhecidos: manifest + custom do config, dedupe por endpoint,
/// com o selecionado primeiro (ordem de failover).
pub async fn all_nodes() -> Result<Vec<NodeEntry>> {
    let mut entries: Vec<NodeEntry> = Vec::new();
    let config = config::load();

    for node in manifest::get_nodes().await? {
        entries.push(NodeEntry {
            name: format!("{} · {}", node.name, host_of(&node.gql_endpoint)),
            endpoint: node.gql_endpoint,
            chain_id: node.chain_id,
            custom: false,
        });
    }
    for custom in &config.custom_nodes {
        if !entries.iter().any(|e| e.endpoint == custom.endpoint) {
            entries.push(custom.clone());
        }
    }

    // selecionado primeiro (é a ordem de failover)
    if let Some(selected) = &config.selected_endpoint {
        if let Some(pos) = entries.iter().position(|e| &e.endpoint == selected) {
            let picked = entries.remove(pos);
            entries.insert(0, picked);
        }
    }
    Ok(entries)
}

/// Health probe de TODOS os nós (paralelo) — a lista que o dropdown da UI exibe.
pub async fn health_check_all() -> Vec<NodeHealth> {
    let nodes = all_nodes().await.unwrap_or_default();
    let mut handles = Vec::new();
    for entry in nodes {
        handles.push(tokio::spawn(async move {
            let client = match GraphQLClient::new(&entry.endpoint) {
                Ok(c) => c,
                Err(e) => {
                    return NodeHealth {
                        entry,
                        ok: false,
                        tip: None,
                        latency_ms: None,
                        error: Some(e.to_string()),
                    }
                }
            };
            let started = Instant::now();
            match tokio::time::timeout(PROBE_TIMEOUT, client.get_tip()).await {
                Ok(Ok(tip)) => NodeHealth {
                    entry,
                    ok: true,
                    tip: Some(tip),
                    latency_ms: Some(started.elapsed().as_millis()),
                    error: None,
                },
                Ok(Err(e)) => NodeHealth {
                    entry,
                    ok: false,
                    tip: None,
                    latency_ms: Some(started.elapsed().as_millis()),
                    error: Some(e.to_string()),
                },
                Err(_) => NodeHealth {
                    entry,
                    ok: false,
                    tip: None,
                    latency_ms: Some(started.elapsed().as_millis()),
                    error: Some("timeout no probe".into()),
                },
            }
        }));
    }
    let mut out = Vec::new();
    for handle in handles {
        if let Ok(health) = handle.await {
            out.push(health);
        }
    }
    out
}

/// O RpcNode COMPLETO do nó selecionado (config) — com grpc pareado,
/// planet_id e genesis_uri, para montar os args de launch do jogo.
pub async fn find_selected_node() -> Result<Option<manifest::RpcNode>> {
    let config = config::load();
    let all = manifest::get_nodes().await?;
    let Some(selected) = config.selected_endpoint else {
        return Ok(all.into_iter().next());
    };
    let found = all.iter().find(|n| n.gql_endpoint == selected).cloned();
    Ok(found.or_else(|| all.into_iter().next()))
}

/// Endpoint atualmente selecionado (config), ou o melhor nó do manifest.
pub async fn current_endpoint() -> Result<(String, i32)> {
    let config = config::load();
    if let Some(selected) = config.selected_endpoint {
        let chain_id = config
            .custom_nodes
            .iter()
            .find(|n| n.endpoint == selected)
            .map(|n| n.chain_id)
            .unwrap_or(-1);
        return Ok((selected, chain_id));
    }
    let best = manifest::get_nodes().await?.into_iter().next();
    match best {
        Some(node) => Ok((node.gql_endpoint, node.chain_id)),
        None => Ok(("http://127.0.0.1:23061/graphql".into(), -1)), // headless local
    }
}

/// Executa uma operação GraphQL com **failover**: tenta o nó selecionado e, em
/// caso de falha de rede/timeout, gira pelos demais (mesmo planeta primeiro).
/// Devolve (resultado, endpoint que funcionou).
pub async fn with_failover<T, F, Fut>(operation: F) -> Result<(T, String)>
where
    F: Fn(GraphQLClient) -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let nodes = all_nodes().await?;
    if nodes.is_empty() {
        anyhow::bail!("nenhum nó conhecido (manifest inacessível e sem custom)");
    }
    let selected = config::load().selected_endpoint;

    // ordem: selecionado → mesmo chain_id do selecionado → resto
    let selected_chain = nodes
        .iter()
        .find(|n| Some(&n.endpoint) == selected.as_ref())
        .map(|n| n.chain_id);
    let mut ordered: Vec<NodeEntry> = nodes
        .iter()
        .filter(|n| Some(&n.endpoint) == selected.as_ref())
        .cloned()
        .collect();
    ordered.extend(
        nodes
            .iter()
            .filter(|n| Some(&n.endpoint) != selected.as_ref() && Some(n.chain_id) == selected_chain)
            .cloned(),
    );
    ordered.extend(
        nodes
            .iter()
            .filter(|n| Some(&n.endpoint) != selected.as_ref() && Some(n.chain_id) != selected_chain)
            .cloned(),
    );

    let mut last_err: Option<anyhow::Error> = None;
    for node in ordered {
        let client = match GraphQLClient::new(&node.endpoint) {
            Ok(c) => c,
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        match operation(client).await {
            Ok(value) => return Ok((value, node.endpoint)),
            Err(e) => {
                eprintln!("[nodes] {} falhou ({e:#}) — failover", node.endpoint);
                last_err = Some(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("todos os nós falharam")))
}

/// Marca o selecionado no config (usado pelo failover bem-sucedido, para a UI
/// refletir o nó em uso).
pub fn remember_working(endpoint: &str) {
    let mut config: LauncherConfig = config::load();
    if config.selected_endpoint.as_deref() != Some(endpoint) {
        config.selected_endpoint = Some(endpoint.to_string());
        let _ = config::save(&config);
    }
}

/// Linha JSON de health para a CLI/UI.
pub fn health_to_json(health: &NodeHealth, selected: Option<&str>) -> serde_json::Value {
    json!({
        "name": health.entry.name,
        "endpoint": health.entry.endpoint,
        "chainId": health.entry.chain_id,
        "custom": health.entry.custom,
        "selected": selected == Some(&health.entry.endpoint),
        "ok": health.ok,
        "tip": health.tip,
        "latencyMs": health.latency_ms,
        "error": health.error,
    })
}

fn host_of(endpoint: &str) -> String {
    endpoint
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or(endpoint)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_extraction() {
        assert_eq!(host_of("https://odin-rpc-1.nine-chronicles.com/graphql"), "odin-rpc-1.nine-chronicles.com");
        assert_eq!(host_of("http://rpc.example.org:23061/graphql"), "rpc.example.org:23061");
    }

    #[test]
    fn stale_tolerance_matches_ecosystem() {
        // Constants.RpcStaleBlockTolerance do app original
        assert_eq!(STALE_TOLERANCE_BLOCKS, 20);
    }
}
