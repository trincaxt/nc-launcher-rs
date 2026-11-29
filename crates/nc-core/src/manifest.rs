//! Seleção de nós — port de `src/utils/nodeSelector.ts` + `planetAccess.ts`:
//! o manifest oficial de planetas (`useNodeHealth` faz o health check em cima).

use anyhow::{Context, Result};
use serde::Deserialize;
use std::time::Duration;

pub const MANIFEST_URL: &str = "https://planets.nine-chronicles.com/planets/";
const HEADLESS_GQL_KEY: &str = "headless.gql";
const HEADLESS_GRPC_KEY: &str = "headless.grpc";

/// URL do registry (vai em `--planet-registry-url`).
pub const REGISTRY_URL: &str = MANIFEST_URL;

#[derive(Debug, Clone)]
pub struct RpcNode {
    /// Nome do planeta do manifest (ex.: "odin").
    pub name: String,
    /// ID do planeta (ex.: "0x000000000000" Odin) — o jogo usa em
    /// `--selected-planet-id`.
    pub planet_id: String,
    /// `headless.gql[i]` — o launcher consulta por GraphQL.
    pub gql_endpoint: String,
    /// `headless.grpc[i]` (PAREADO POR ÍNDICE com o gql) — o JOGO conecta aqui.
    pub grpc_endpoint: String,
    /// `genesisUri` do planeta (vai em `--genesis-block-path`).
    pub genesis_uri: Option<String>,
    /// Pares de bridge do planeta (transferência interplanetária).
    pub bridges: std::collections::HashMap<String, BridgePair>,
    /// 0 = odin, 1 = heimdall, 2 = thor, -1 = desconhecido.
    pub chain_id: i32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BridgePair {
    /// Endereço do agente bridge no planeta ATUAL — transferAsset para cá com
    /// memo = destinatário final é a transferência interplanetária.
    pub agent: String,
    #[serde(default)]
    pub avatar: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PlanetDto {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(rename = "genesisUri", default)]
    genesis_uri: Option<String>,
    #[serde(rename = "rpcEndpoints", default)]
    rpc_endpoints: Option<std::collections::HashMap<String, Vec<String>>>,
    /// Pares de bridge: `<planetId de destino>` → {agent, avatar}.
    #[serde(default)]
    bridges: Option<std::collections::HashMap<String, BridgePair>>,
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
    for mut planet in planets {
        let Some(rpc) = planet.rpc_endpoints.as_ref() else {
            continue;
        };
        let Some(gql_list) = rpc.get(HEADLESS_GQL_KEY) else {
            continue;
        };
        // headless.gql[i] ↔ headless.grpc[i]: PAREADOS POR ÍNDICE (o TS exige
        // mesmo length e casa por índice — é por eles que o jogo conecta)
        let grpc_list = rpc
            .get(HEADLESS_GRPC_KEY)
            .cloned()
            .unwrap_or_default();
        // bridges do planeta (movido uma vez; os nós do MESMO planeta os compartilham)
        let bridges = planet.bridges.take().unwrap_or_default();
        for (i, gql) in gql_list.iter().enumerate() {
            nodes.push(RpcNode {
                name: planet.name.clone(),
                planet_id: planet.id.clone(),
                gql_endpoint: gql.clone(),
                grpc_endpoint: grpc_list.get(i).cloned().unwrap_or_default(),
                genesis_uri: planet.genesis_uri.clone(),
                bridges: bridges.clone(),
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
