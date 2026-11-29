//! Seleção de nós — port de `src/utils/nodeSelector.ts` + `planetAccess.ts`:
//! o manifest oficial de planetas (`useNodeHealth` faz o health check em cima).

use anyhow::{Context, Result};
use serde::Deserialize;
use std::time::Duration;

pub const MANIFEST_URL: &str = "https://planets.nine-chronicles.com/planets/";
const HEADLESS_GQL_KEY: &str = "headless.gql";

#[derive(Debug, Clone)]
pub struct RpcNode {
    pub name: String,
    pub gql_endpoint: String,
    pub chain_id: i32,
}

#[derive(Debug, Deserialize)]
struct PlanetDto {
    #[serde(default)]
    name: String,
    #[serde(rename = "rpcEndpoints", default)]
    rpc_endpoints: Option<std::collections::HashMap<String, Vec<String>>>,
}

fn chain_id_of(planet_name: &str) -> i32 {
    match planet_name.to_ascii_lowercase().as_str() {
        "odin" => 0,
        "heimdall" => 1,
        "thor" => 2,
        _ => -1,
    }
}

/// Baixa o manifest oficial e devolve um nó por endpoint GraphQL.
pub async fn get_nodes() -> Result<Vec<RpcNode>> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .context("cliente HTTP")?;
    let json = http
        .get(MANIFEST_URL)
        .send()
        .await
        .context("manifest de planetas inacessível")?
        .error_for_status()
        .context("manifest respondeu com erro")?
        .text()
        .await?;

    let planets: Vec<PlanetDto> =
        serde_json::from_str(&json).context("manifest vazio/inválido")?;

    let mut nodes = Vec::new();
    for planet in planets {
        let Some(endpoints) = planet
            .rpc_endpoints
            .as_ref()
            .and_then(|m| m.get(HEADLESS_GQL_KEY))
        else {
            continue;
        };
        for endpoint in endpoints {
            nodes.push(RpcNode {
                name: planet.name.clone(),
                gql_endpoint: endpoint.clone(),
                chain_id: chain_id_of(&planet.name),
            });
        }
    }
    Ok(nodes)
}

/// `nodeSelector.ts`: escolhe o nó com menor latência (probe do tip).
pub async fn pick_best_node(
    nodes: &[RpcNode],
    probe_count: usize,
) -> Result<Option<(RpcNode, i64, u128)>> {
    let mut best: Option<(RpcNode, i64, u128)> = None;
    for node in nodes.iter().take(probe_count.max(1)) {
        let client = crate::graphql::GraphQLClient::new(&node.gql_endpoint)?;
        let started = std::time::Instant::now();
        match client.get_tip().await {
            Ok(tip) if tip > 0 => {
                let elapsed = started.elapsed().as_millis();
                if best.as_ref().map(|(_, _, ms)| elapsed < *ms).unwrap_or(true) {
                    best = Some((node.clone(), tip, elapsed));
                }
            }
            _ => continue,
        }
    }
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_ids_match_planets() {
        assert_eq!(chain_id_of("odin"), 0);
        assert_eq!(chain_id_of("Heimdall"), 1);
        assert_eq!(chain_id_of("THOR"), 2);
        assert_eq!(chain_id_of("outro"), -1);
    }
}
