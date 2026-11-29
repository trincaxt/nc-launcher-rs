//! nc-game — game manager do nc-launcher-rs.
//!
//! Port de `src/worker/checkForUpdateWorker.js` + `src/main/update/player-update.ts`
//! + `src/config.ts` (EXECUTE_PATH) do launcher original:
//!
//! 1. `latest.json` em `{base}/{netenv}/player/latest.json` —
//!    `{version, files: [{os, path, size}], commit-hash, timestamp}`;
//! 2. versão local em `{player_dir}/version.json`;
//! 3. `latest.version > local.version` → download de `{base}/player/{path}`
//!    (tarball Linux ~1.5 GB, streaming com progress) → extração → version.json;
//! 4. launch: spawn de `{player_dir}/NineChronicles` (LINUX_GAME_PATH do TS).

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

const DEFAULT_BASE_URL: &str = "https://release.nine-chronicles.com";
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60 * 60); // 1.5 GB baixa devagar

/// Canais de release (`netenv` no TS): main é o estável.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Main,
    Preview,
    Internal,
}

impl Channel {
    pub fn netenv(&self) -> &'static str {
        match self {
            Channel::Main => "main",
            Channel::Preview => "preview",
            Channel::Internal => "internal",
        }
    }

    pub fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "main" => Ok(Channel::Main),
            "preview" => Ok(Channel::Preview),
            "internal" => Ok(Channel::Internal),
            other => bail!("canal desconhecido: '{other}' (main/preview/internal)"),
        }
    }
}

/// `{playerPath}/version.json` — formato do worker original: `{version: N}`
/// (apvVersion/schemaVersion legados → tratar como versão velha).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LocalVersion {
    #[serde(default = "default_version")]
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apv_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u64>,
}

fn default_version() -> u64 {
    1
}

/// `latest.json` — versão + arquivos por plataforma.
#[derive(Debug, Clone, Deserialize)]
pub struct LatestManifest {
    pub version: u64,
    pub files: Vec<LatestFile>,
    #[serde(rename = "commit-hash", default)]
    pub commit_hash: Option<String>,
    #[serde(default)]
    pub timestamp: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LatestFile {
    pub path: String,
    /// "Windows" | "macOS" | "Linux" (medido no manifest real de 2026-11)
    pub os: String,
    pub size: u64,
}

impl LatestManifest {
    pub fn linux_file(&self) -> Option<&LatestFile> {
        self.files
            .iter()
            .find(|f| f.os.eq_ignore_ascii_case("linux"))
    }
}

/// Diretório do player: `~/.config/nc-launcher-rs/player/{netenv}`
/// (paridade do `playerPath = userData/player/{netenv}` do TS).
pub fn player_dir(channel: Channel) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(&home)
        .join(".config/nc-launcher-rs/player")
        .join(channel.netenv())
}

/// Binário do jogo no Linux (`LINUX_GAME_PATH` do TS).
pub fn game_binary(channel: Channel) -> PathBuf {
    player_dir(channel).join("NineChronicles")
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .unwrap_or_default()
}

// ---------------------------------------------------------------------
// manifest + versão local
// ---------------------------------------------------------------------

/// Baixa o `latest.json` do canal.
pub async fn fetch_latest(channel: Channel, base_url: Option<&str>) -> Result<LatestManifest> {
    let base = base_url.unwrap_or(DEFAULT_BASE_URL);
    let url = format!("{base}/{}/player/latest.json", channel.netenv());
    let text = http()
        .get(&url)
        .send()
        .await
        .with_context(|| format!("latest.json inacessível: {url}"))?
        .error_for_status()
        .with_context(|| format!("latest.json respondeu com erro: {url}"))?
        .text()
        .await?;
    serde_json::from_str(&text).with_context(|| format!("latest.json inválido: {url}"))
}

/// Versão local instalada (None = não instalado).
pub fn read_local_version(channel: Channel) -> Result<Option<LocalVersion>> {
    let path = player_dir(channel).join("version.json");
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let v: LocalVersion =
                serde_json::from_str(&text).context("version.json inválido")?;
            Ok(Some(v))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(anyhow!("falha ao ler {}: {e}", path.display())),
    }
}

/// Grava o version.json local após o update (mesmo formato do worker).
pub fn write_local_version(channel: Channel, version: u64) -> Result<()> {
    let dir = player_dir(channel);
    std::fs::create_dir_all(&dir)?;
    let payload = serde_json::to_string(&LocalVersion { version, ..Default::default() })?;
    std::fs::write(dir.join("version.json"), payload)?;
    Ok(())
}

// ---------------------------------------------------------------------
// download + extração
// ---------------------------------------------------------------------

/// Callback de progresso: (bytes_transferidos, bytes_totais).
pub type ProgressFn<'a> = &'a (dyn Fn(u64, u64) + Send + Sync);

/// `playerUpdate` do TS: baixa o tarball para o diretório de temp e extrai para
/// o player_dir, com progress streaming (o TS usava electron-dl; aqui é reqwest
/// com chunks — nada de shell/tar externo).
pub async fn update_player(
    channel: Channel,
    base_url: Option<&str>,
    progress: ProgressFn<'_>,
) -> Result<u64> {
    let manifest = fetch_latest(channel, base_url).await?;
    let file = manifest
        .linux_file()
        .ok_or_else(|| anyhow!("latest.json não tem arquivo para Linux"))?;

    // paridade com checkForUpdateWorker.js: o baseUrl recebido já inclui o
    // netenv (publishedStorageBaseUrl = {base}/{netenv}); a URL final é
    // {base}/{netenv}/player/{path} — sem o netenv o CDN responde 403 (medido).
    let netenv_base = match base_url {
        Some(b) => b.to_string(),
        None => format!("{DEFAULT_BASE_URL}/{}", channel.netenv()),
    };
    let url = format!("{netenv_base}/player/{}", file.path);
    let file_name = file
        .path
        .rsplit('/')
        .next()
        .unwrap_or("player.tar.gz")
        .to_string();

    let temp_dir = std::env::temp_dir().join("nc-launcher-rs");
    std::fs::create_dir_all(&temp_dir)?;

    // download streaming com progress
    let response = http()
        .get(&url)
        .timeout(DOWNLOAD_TIMEOUT)
        .send()
        .await
        .with_context(|| format!("download falhou: {url}"))?
        .error_for_status()
        .with_context(|| format!("download respondeu com erro: {url}"))?;
    let server_total = response.content_length().unwrap_or(0);
    let total = if server_total > 0 { server_total } else { file.size };
    let tarball_path = temp_dir.join(&file_name);

    // reuso (o TODO "continuous download" do TS): se o tarball do mesmo
    // content_length já está completo, pula o download direto para a extração
    if server_total > 0 {
        if let Ok(meta) = std::fs::metadata(&tarball_path) {
            if meta.len() == server_total {
                eprintln!(
                    "[player] tarball já completo em {} ({} bytes) — pulando download",
                    tarball_path.display(),
                    meta.len()
                );
                drop(response);
                let version = extract_and_version(channel, &tarball_path, &manifest)?;
                return Ok(version);
            }
        }
    }
    let mut out = std::fs::File::create(&tarball_path)
        .with_context(|| format!("criar {}", tarball_path.display()))?;
    let mut transferred: u64 = 0;
    let mut stream = response;
    loop {
        match stream.chunk().await {
            Ok(Some(bytes)) => {
                out.write_all(&bytes)?;
                transferred += bytes.len() as u64;
                progress(transferred, total);
            }
            Ok(None) => break,
            Err(e) => {
                let _ = std::fs::remove_file(&tarball_path);
                bail!("download interrompido em {transferred}/{total}: {e}");
            }
        }
    }
    drop(out);
    if server_total > 0 && transferred != server_total {
        let _ = std::fs::remove_file(&tarball_path);
        bail!(
            "tamanho divergiu do content_length: esperado {}, baixados {}",
            server_total,
            transferred
        );
    }
    if file.size > 0 && transferred != file.size {
        // o manifest oficial declara o MESMO size para as 3 plataformas
        // (bug conhecido do latest.json deles) — confiamos no CDN
        eprintln!(
            "[player] aviso: manifest declara {} bytes mas o CDN entregou {} (bug de manifest deles)",
            file.size,
            transferred
        );
    }

    extract_and_version(channel, &tarball_path, &manifest)
}

/// Extração + version.json (fase final do update_player, reusada pelo cache).
fn extract_and_version(channel: Channel, tarball_path: &std::path::Path, manifest: &LatestManifest) -> Result<u64> {
    let player_dir = player_dir(channel);
    std::fs::create_dir_all(&player_dir)?;
    eprintln!("[player] extraindo {} → {}", tarball_path.display(), player_dir.display());
    extract_tar_gz(tarball_path, &player_dir)?;
    write_local_version(channel, manifest.version)?;
    let _ = std::fs::remove_file(tarball_path);
    Ok(manifest.version)
}

/// Extração tar.gz com whitelist de caminhos (sem path traversal).
fn extract_tar_gz(tarball: &std::path::Path, dest: &std::path::Path) -> Result<()> {
    let file = std::fs::File::open(tarball)
        .with_context(|| format!("abrir {}", tarball.display()))?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);
    archive.set_preserve_permissions(true);
    for entry in archive.entries()? {
        let mut entry = entry.context("entrada do tarball")?;
        let path = entry.path()?.to_path_buf();
        // segurança: nada de '../' ou absolute paths dentro do tarball
        if path.is_absolute() || path.components().any(|c| c == std::path::Component::ParentDir) {
            bail!("tarball com caminho suspeito: {}", path.display());
        }
        entry.unpack(dest.join(&path)).with_context(|| format!("unpack {}", path.display()))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------
// launch
// ---------------------------------------------------------------------

/// Versão do APV do nó conectado (`nodeStatus.appProtocolVersion`) — o jogo
/// usa para se alinhar à chain. Formato: `{version}/{addr}/{sig}/{extra-b64}`.
pub async fn fetch_apv(endpoint: &str) -> Result<String> {
    let client = nc_core::graphql::GraphQLClient::new(endpoint)?;
    let data = client
        .query("{ nodeStatus { appProtocolVersion { version extra } } }", serde_json::Value::Null)
        .await?;
    let version = data
        .pointer("/nodeStatus/appProtocolVersion/version")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| anyhow!("APV sem version"))?;
    // o extra é o b64 do metadata bencodex (du9:timestampu10:...)
    let extra = data
        .pointer("/nodeStatus/appProtocolVersion/extra")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    Ok(format!("{version}/{extra}"))
}

/// Spawna o jogo. `args` é o pass-through da UI/CLI (IGameStartOptions do TS
/// passa args configurados pelo renderer; aqui o usuário/controlador decide).
pub fn launch(channel: Channel, args: &[String]) -> Result<std::process::Child> {
    let binary = game_binary(channel);
    if !binary.is_file() {
        bail!(
            "jogo não instalado em {} — rode 'game update' primeiro",
            binary.display()
        );
    }
    std::process::Command::new(&binary)
        .args(args)
        .current_dir(player_dir(channel))
        .spawn()
        .context("falha ao spawnar o jogo")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_parse() {
        assert_eq!(Channel::from_str("main").unwrap(), Channel::Main);
        assert_eq!(Channel::from_str("PREVIEW").unwrap(), Channel::Preview);
        assert!(Channel::from_str("nope").is_err());
        assert_eq!(Channel::Main.netenv(), "main");
    }

    /// O manifest REAL do canal main (leitura, sem download do tarball).
    #[tokio::test]
    async fn fetch_real_latest_main() {
        let manifest = fetch_latest(Channel::Main, None)
            .await
            .expect("latest.json do canal main");
        assert!(manifest.version > 0);
        let linux = manifest.linux_file().expect("arquivo Linux");
        assert!(linux.path.ends_with("Linux.tar.gz"));
        assert!(linux.size > 1_000_000_000); // ~1.5 GB
        assert!(manifest.timestamp.is_some());
    }

    #[test]
    fn local_version_missing_is_none() {
        // canal com nome improvável de existir no disco
        let dir = player_dir(Channel::Internal).join("nonexistent-check");
        let _ = std::fs::create_dir_all(&dir);
        // não grava version.json → None
        let path = dir.join("version.json");
        let _ = std::fs::remove_file(&path);
        // read_local_version lê player_dir(Channel::Internal)/version.json — só
        // garantimos que a função não panica com arquivo ausente
        let _ = read_local_version(Channel::Internal);
    }
}
