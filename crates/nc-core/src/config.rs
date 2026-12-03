//! Configuração do launcher — análogo ao "Open config file" do launcher
//! original (`src/config.ts`): um JSON simples persistido em
//! `{config_dir}/nc-launcher-rs/config.json` (Linux `~/.config`, Windows
//! `%APPDATA%`, macOS `~/Library/Application Support`) com o nó selecionado e
//! os nós customizados do usuário (ex.: o headless local).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const CONFIG_DIR: &str = "nc-launcher-rs";

/// Um nó conhecido do usuário: os do manifest + os customizados.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeEntry {
    /// Nome de exibição (ex.: "odin · odin-rpc-1", "local (meu headless)").
    pub name: String,
    pub endpoint: String,
    /// 0 = odin, 1 = heimdall, 2 = thor, -1 = desconhecido/custom.
    pub chain_id: i32,
    /// true se foi adicionado manualmente pelo usuário (não vem do manifest).
    #[serde(default)]
    pub custom: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LauncherConfig {
    /// Endpoint do nó selecionado (o que o seletor da UI marca).
    #[serde(default)]
    pub selected_endpoint: Option<String>,
    /// Nós customizados adicionados pelo usuário (persistidos; os do manifest
    /// são sempre re-baixados).
    #[serde(default)]
    pub custom_nodes: Vec<NodeEntry>,
    /// Idioma da UI ("en", "pt-BR", "ko"...) — Settings do launcher original.
    #[serde(default)]
    pub language: Option<String>,
    /// "Keep launcher on tray when closed" — fechar minimiza para a tray.
    #[serde(default)]
    pub keep_on_tray: bool,
    /// Tema visual ("official" = bg.jpg do 9c-launcher, "community" = art.jpg).
    #[serde(default)]
    pub theme: Option<String>,
}

/// Base de configuração do SO: `~/.config` (Linux), `%APPDATA%` (Windows),
/// `~/Library/Application Support` (macOS).
pub fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home).join(".config")
    })
}

pub fn config_path() -> PathBuf {
    config_dir().join(CONFIG_DIR).join("config.json")
}

pub fn load() -> LauncherConfig {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(config: &LauncherConfig) -> Result<()> {
    let path = config_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).context("falha ao criar o diretório de config")?;
    }
    let text = serde_json::to_string_pretty(config)?;
    std::fs::write(&path, text).context("falha ao gravar config")?;
    Ok(())
}

/// Seleciona um nó (por endpoint) e persiste.
pub fn select_node(endpoint: &str) -> Result<NodeEntry> {
    let mut config = load();
    config.selected_endpoint = Some(endpoint.to_string());
    save(&config)?;
    Ok(NodeEntry {
        name: String::new(),
        endpoint: endpoint.to_string(),
        chain_id: -1,
        custom: false,
    })
}

/// Adiciona um nó customizado (dedupe por endpoint) e persiste.
pub fn add_custom_node(name: &str, endpoint: &str, chain_id: i32) -> Result<NodeEntry> {
    let mut config = load();
    config
        .custom_nodes
        .retain(|n| n.endpoint != endpoint);
    let entry = NodeEntry {
        name: name.to_string(),
        endpoint: endpoint.to_string(),
        chain_id,
        custom: true,
    };
    config.custom_nodes.push(entry.clone());
    save(&config)?;
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn roundtrip_select_and_custom() {
        // isola a config num diretório temporário: dirs::config_dir() usa
        // XDG_CONFIG_HOME (e HOME como fallback) no Unix
        let original_home = std::env::var("HOME").ok();
        let original_xdg = std::env::var("XDG_CONFIG_HOME").ok();
        let tmp = std::env::temp_dir().join(format!("ncl-test-{}", std::process::id()));
        std::env::set_var("HOME", &tmp);
        std::env::set_var("XDG_CONFIG_HOME", &tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        assert!(load().selected_endpoint.is_none());
        let entry = add_custom_node("custom rpc", "https://custom-rpc.example.org/graphql", -1).unwrap();
        assert!(entry.custom);
        select_node("https://custom-rpc.example.org/graphql").unwrap();

        let loaded = load();
        assert_eq!(
            loaded.selected_endpoint.as_deref(),
            Some("https://custom-rpc.example.org/graphql")
        );
        assert_eq!(loaded.custom_nodes.len(), 1);
        assert_eq!(loaded.custom_nodes[0].name, "custom rpc");

        // dedupe por endpoint
        add_custom_node("outro nome", "https://custom-rpc.example.org/graphql", -1).unwrap();
        assert_eq!(load().custom_nodes.len(), 1);

        let _ = std::fs::remove_dir_all(&tmp);
        match original_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        match original_xdg {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }
}
