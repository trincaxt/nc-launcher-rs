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
//! 4. launch: spawn de `{player_dir}/NineChronicles` (Linux), `NineChronicles.exe`
//!    (Windows) ou `NineChronicles.app/Contents/MacOS/NineChronicles` (macOS).

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use zeroize::Zeroizing;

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

    pub fn current_os_file(&self) -> Option<&LatestFile> {
        let target_os = if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        };
        self.files
            .iter()
            .find(|f| f.os.eq_ignore_ascii_case(target_os))
    }
}

/// Diretório do player: `config_dir/nc-launcher-rs/player/{netenv}`
/// (paridade do `playerPath = userData/player/{netenv}` do TS).
pub fn player_dir(channel: Channel) -> PathBuf {
    nc_core::config::config_dir()
        .join("nc-launcher-rs")
        .join("player")
        .join(channel.netenv())
}

/// Binário do jogo por plataforma (`LINUX_GAME_PATH` / `WIN_GAME_PATH` / `MAC_GAME_PATH` do TS).
pub fn game_binary(channel: Channel) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        player_dir(channel).join("NineChronicles.exe")
    }
    #[cfg(target_os = "macos")]
    {
        player_dir(channel).join("NineChronicles.app/Contents/MacOS/NineChronicles")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        player_dir(channel).join("NineChronicles")
    }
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
        .current_os_file()
        .ok_or_else(|| anyhow!("latest.json não tem arquivo para este sistema operacional"))?;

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
    if let Err(e) = verify_download_size(transferred, server_total, file.size) {
        let _ = std::fs::remove_file(&tarball_path);
        return Err(e);
    }

    extract_and_version(channel, &tarball_path, &manifest)
}

/// Content-Length é a fonte de verdade; o `size` do manifest oficial é o
/// mesmo para as 3 plataformas (bug conhecido), então só divergência sem
/// Content-Length aborta.
fn verify_download_size(transferred: u64, server_total: u64, manifest_size: u64) -> Result<()> {
    if server_total > 0 {
        if transferred != server_total {
            bail!(
                "tamanho divergiu do content_length: esperado {server_total}, baixados {transferred}"
            );
        }
        if manifest_size > 0 && transferred != manifest_size {
            eprintln!(
                "[player] aviso: manifest declara {manifest_size} bytes mas o CDN entregou {transferred} (bug de manifest deles)"
            );
        }
        return Ok(());
    }
    if manifest_size > 0 && transferred != manifest_size {
        bail!("tamanho divergiu do manifesto: esperado {manifest_size}, baixados {transferred}");
    }
    Ok(())
}

/// Extração + version.json (fase final do update_player, reusada pelo cache).
fn extract_and_version(channel: Channel, tarball_path: &std::path::Path, manifest: &LatestManifest) -> Result<u64> {
    let player_dir = player_dir(channel);
    std::fs::create_dir_all(&player_dir)?;
    eprintln!("[player] extraindo {} → {}", tarball_path.display(), player_dir.display());
    let is_zip = tarball_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("zip"))
        .unwrap_or(false);
    if is_zip {
        extract_zip(tarball_path, &player_dir)?;
    } else {
        extract_tar_gz(tarball_path, &player_dir)?;
    }
    ensure_game_executable(channel);
    write_local_version(channel, manifest.version)?;
    let _ = std::fs::remove_file(tarball_path);
    Ok(manifest.version)
}

/// Extração zip com proteção contra path traversal (Windows / macOS).
fn extract_zip(archive_path: &std::path::Path, dest: &std::path::Path) -> Result<()> {
    let file = std::fs::File::open(archive_path)
        .with_context(|| format!("abrir {}", archive_path.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("zip inválido")?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).context("entrada do zip")?;
        let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            let name = entry
                .name()
                .map(|n| n.to_string())
                .unwrap_or_else(|_| "<nome inválido>".into());
            bail!("zip com caminho suspeito: {name}");
        };
        let out_path = dest.join(&rel_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out_file = std::fs::File::create(&out_path)
                .with_context(|| format!("criar {}", out_path.display()))?;
            std::io::copy(&mut entry, &mut out_file)?;
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                // nunca preserva SUID/SGID/sticky de um zip (RUSTSEC-2026-0367)
                let _ = std::fs::set_permissions(
                    &out_path,
                    std::fs::Permissions::from_mode(mode & 0o777),
                );
            }
        }
    }
    Ok(())
}

/// Extração tar.gz com whitelist de caminhos (sem path traversal).
fn extract_tar_gz(tarball: &std::path::Path, dest: &std::path::Path) -> Result<()> {
    let file = std::fs::File::open(tarball)
        .with_context(|| format!("abrir {}", tarball.display()))?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);
    // default false: mascara SUID/SGID/sticky (mesma política do zip)
    for entry in archive.entries()? {
        let mut entry = entry.context("entrada do tarball")?;
        let path = entry.path()?.to_path_buf();
        // segurança: nada de '../' ou absolute paths dentro do tarball
        if is_suspicious_tar_path(&path) {
            bail!("tarball com caminho suspeito: {}", path.display());
        }
        // unpack_in valida canonicalização/symlinks e recusa caminhos fora de dest
        if !entry
            .unpack_in(dest)
            .with_context(|| format!("unpack {}", path.display()))?
        {
            bail!("tarball com caminho suspeito: {}", path.display());
        }
    }
    Ok(())
}

fn is_suspicious_tar_path(path: &std::path::Path) -> bool {
    path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
}

/// Garante o bit de execução no binário do jogo após extrair (Unix).
#[cfg(unix)]
fn ensure_game_executable(channel: Channel) {
    use std::os::unix::fs::PermissionsExt;
    let binary = game_binary(channel);
    if binary.is_file() {
        let _ = std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755));
    }
}

#[cfg(not(unix))]
fn ensure_game_executable(_channel: Channel) {}

// ---------------------------------------------------------------------
// launch
// ---------------------------------------------------------------------

/// APV COMPLETO do nó — `{version}/{signer}/{b64(sig)}/{extra}` — exatamente o
/// formato `AppProtocolVersion.ToString()` do Libplanet (o que vai em
/// `--app-protocol-version`). O GraphQL devolve signature em HEX; o APV usa
/// BASE64. Extra já vem b64. Testado contra o paste do usuário (v200510).
pub async fn fetch_full_apv(endpoint: &str) -> Result<String> {
    let client = nc_core::graphql::GraphQLClient::new(endpoint)?;
    let data = client
        .query(
            "{ nodeStatus { appProtocolVersion { version signer signature extra } } }",
            serde_json::Value::Null,
        )
        .await?;
    let apv = data
        .pointer("/nodeStatus/appProtocolVersion")
        .ok_or_else(|| anyhow!("appProtocolVersion ausente"))?;
    let version = apv
        .get("version")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| anyhow!("APV sem version"))?;
    let signer = apv
        .get("signer")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .trim_start_matches("0x")
        .to_string();
    let sig_hex = apv
        .get("signature")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let sig_bytes = hex::decode(sig_hex).context("signature do APV não é hex")?;
    // Libplanet AppProtocolVersion.ToString(): base64 com '/' → '.' (a barra
    // é o separador do token). O extra do GraphQL é HEX do metadata bencodex
    // (não b64!) — mesmo tratamento.
    let sig_b64 = base64_std(&sig_bytes).replace('/', ".");
    let extra = match apv.get("extra").and_then(|v| v.as_str()) {
        Some(hex_extra) if !hex_extra.is_empty() => {
            let extra_bytes = hex::decode(hex_extra).context("extra do APV não é hex")?;
            base64_std(&extra_bytes).replace('/', ".")
        }
        _ => String::new(),
    };

    Ok(match extra.is_empty() {
        true => format!("{version}/{signer}/{sig_b64}"),
        false => format!("{version}/{signer}/{sig_b64}/{extra}"),
    })
}

/// base64 padrão (mesmo esquema do token do 9capi).
fn base64_std(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | (b[2] as u32);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Contexto de launch — paridade dos args de `game.ts startGame`.
pub struct GameLaunchContext {
    /// 32 bytes crus da private key. Fica em `Zeroizing` e nunca entra no argv
    /// quando o cliente suporta `--private-key-stdin`.
    pub private_key: Zeroizing<[u8; 32]>,
    pub planet_id: String,
    /// host do gqlUrl do nó selecionado (só o host, sem porta/protocolo).
    pub rpc_server_host: String,
    /// porta do grpcUrl PAREADO do mesmo nó.
    pub rpc_server_port: u16,
    /// genesisUri do planeta.
    pub genesis_block_path: String,
    /// APV completo (fetch_full_apv).
    pub app_protocol_version: String,
    pub planet_registry_url: String,
    pub language: String,
}

/// `initializePlayerArgs` de game.ts — a lista EXATA de argumentos, sem a
/// private key (ela vai por stdin quando o cliente suporta).
pub fn build_launch_args(ctx: &GameLaunchContext) -> Vec<String> {
    vec![
        "--rpc-client".to_string(),
        format!("--rpc-server-host={}", ctx.rpc_server_host),
        format!("--rpc-server-port={}", ctx.rpc_server_port),
        format!("--selected-planet-id={}", ctx.planet_id),
        format!("--genesis-block-path={}", ctx.genesis_block_path),
        format!("--language={}", ctx.language),
        format!("--app-protocol-version={}", ctx.app_protocol_version),
        format!("--planet-registry-url={}", ctx.planet_registry_url),
    ]
}

/// Fallback para clientes antigos: a chave volta ao argv. Só use quando
/// `client_supports_stdin_key` for false; o argv do filho fica legível.
pub fn build_legacy_launch_args(ctx: &GameLaunchContext, key_hex: &str) -> Vec<String> {
    let mut args = build_launch_args(ctx);
    args.insert(0, format!("--private-key={key_hex}"));
    args
}

/// O cliente é Mono ou IL2CPP. O nome da opção aparece como string UTF-16LE
/// nos assemblies Mono (`Nekoyume.dll`) e como UTF-8/UTF-16 no metadata IL2CPP.
/// Ler o arquivo é barato (~4 MB no build Mono) e evita fixar um número de
/// versão que o build customizado pode não seguir.
pub fn client_supports_stdin_key(channel: Channel) -> bool {
    client_supports_stdin_key_in(&player_dir(channel))
}

fn client_supports_stdin_key_in(dir: &std::path::Path) -> bool {
    let candidates = [
        dir.join("NineChronicles_Data/Managed/Nekoyume.dll"),
        dir.join("NineChronicles_Data/Managed/Assembly-CSharp.dll"),
        dir.join("NineChronicles_Data/il2cpp_data/Metadata/global-metadata.dat"),
        dir.join("NineChronicles.app/Contents/Resources/Data/Managed/Nekoyume.dll"),
        dir.join("NineChronicles.app/Contents/Resources/Data/il2cpp_data/Metadata/global-metadata.dat"),
    ];
    // The attribute string is `private-key-stdin` (no leading dashes); the
    // CommandLine library adds `--` at runtime. Search the bare name so the
    // probe matches the client assembly, not only log/comment text.
    let utf8 = b"private-key-stdin";
    let utf16: Vec<u8> = "private-key-stdin"
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();

    candidates.iter().any(|path| {
        let Ok(bytes) = std::fs::read(path) else {
            return false;
        };
        contains_bytes(&bytes, utf8) || contains_bytes(&bytes, &utf16)
    })
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|window| window == needle)
}

/// Linux: `PR_SET_DUMPABLE=0` makes `/proc/<pid>/mem` owned by root. Wait for
/// that transition before writing the key into the child's stdin, so a
/// same-UID process cannot read the pipe during the startup window.
/// Returns true immediately when the launcher is root (it can read anything).
#[cfg(target_os = "linux")]
async fn wait_non_dumpable(pid: u32, timeout: Duration) -> bool {
    use std::os::unix::fs::MetadataExt;

    if unsafe { libc::geteuid() } == 0 {
        return true;
    }

    let path = format!("/proc/{pid}/mem");
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if std::fs::metadata(&path)
            .map(|metadata| metadata.uid() == 0)
            .unwrap_or(false)
        {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    false
}

/// Host de uma URL gql ("https://odin-rpc-1.nine-chronicles.com/graphql" → host).
pub fn url_host(url: &str) -> Result<String> {
    let after_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| anyhow!("URL sem esquema: {url}"))?;
    let host = after_scheme.split('/').next().unwrap_or("");
    if host.is_empty() {
        bail!("URL sem host: {url}");
    }
    Ok(host.to_string())
}

/// Porta de um endpoint grpc ("http://host:31238" → 31238).
pub fn grpc_port(grpc_url: &str) -> Result<u16> {
    let after_scheme = grpc_url
        .strip_prefix("https://")
        .or_else(|| grpc_url.strip_prefix("http://"))
        .unwrap_or(grpc_url);
    let host_port = after_scheme.split('/').next().unwrap_or("");
    let (_host, port) = host_port
        .rsplit_once(':')
        .ok_or_else(|| anyhow!("grpc sem porta: {grpc_url}"))?;
    port.parse().context("porta grpc inválida")
}

/// Spawna o jogo (tokio::process — o chamador pode aguardar a saída para
/// habilitar/desabilitar o botão de launch). `args` é o pass-through da
/// UI/CLI (IGameStartOptions do TS passa args configurados pelo renderer).
///
/// Com `private_key`, adiciona `--private-key-stdin` e escreve os 32 bytes
/// crus no pipe do filho; o pipe é fechado ao sair deste escopo. A chave não
/// aparece no argv do jogo.
pub async fn launch(
    channel: Channel,
    args: &[String],
    private_key: Option<&[u8]>,
) -> Result<tokio::process::Child> {
    let binary = game_binary(channel);
    if !binary.is_file() {
        bail!(
            "jogo não instalado em {} — rode 'game update' primeiro",
            binary.display()
        );
    }

    launch_binary(&binary, &player_dir(channel), args, private_key).await
}

async fn launch_binary(
    binary: &Path,
    cwd: &Path,
    args: &[String],
    private_key: Option<&[u8]>,
) -> Result<tokio::process::Child> {
    let mut command = tokio::process::Command::new(binary);
    command.args(args).current_dir(cwd);
    if private_key.is_some() {
        command.arg("--private-key-stdin").stdin(Stdio::piped());
    }

    let mut child = command.spawn().context("falha ao spawnar o jogo")?;
    if let Some(key) = private_key {
        #[cfg(target_os = "linux")]
        {
            let pid = child
                .id()
                .ok_or_else(|| anyhow!("jogo não devolveu pid"))?;
            if !wait_non_dumpable(pid, Duration::from_secs(15)).await {
                let _ = child.kill().await;
                return Err(anyhow!(
                    "cliente não entrou em estado non-dumpable em 15s; \
                     abortando o envio da private key"
                ));
            }
        }

        if let Err(e) = write_private_key(&mut child, key).await {
            let _ = child.kill().await;
            return Err(e);
        }
    }

    Ok(child)
}

async fn write_private_key(
    child: &mut tokio::process::Child,
    key: &[u8],
) -> Result<()> {
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("stdin do jogo indisponível"))?;
    stdin
        .write_all(key)
        .await
        .context("falha ao enviar a private key por stdin")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vetor congelado: APV completo do nó do usuário (v200510) reconstruído
    /// a partir dos campos do GraphQL — deve bater byte-a-byte com o APV que
    /// o launcher oficial exibe/usa.
    #[test]
    fn full_apv_matches_frozen_vector() {
        // reconstrução com os campos reais (mesmos valores do nó local)
        let version = 200510i64;
        let signer = "AB2da648b9154F2cCcAFBD85e0Bc3d51f97330Fc";
        let sig_hex = "3044022003697f86010eeaf9ec706b36c852f232e04752fbe8451be4d40253d9ac559b0e02202c752162c590b27db615a568bec696c50657b60192b64619afb44ae990bfc0a8";
        let extra_hex = "6475393a74696d657374616d707531303a323032362d31312d323365";

        let sig_b64 = base64_std(&hex::decode(sig_hex).unwrap()).replace('/', ".");
        let extra_b64 = base64_std(&hex::decode(extra_hex).unwrap()).replace('/', ".");
        let apv = format!("{version}/{signer}/{sig_b64}/{extra_b64}");
        assert_eq!(
            apv,
            "200510/AB2da648b9154F2cCcAFBD85e0Bc3d51f97330Fc/\
             MEQCIANpf4YBDur57HBrNshS8jLgR1L76EUb5NQCU9msVZsOAiAsdSFixZCyfbYVpWi+xpbFBle2AZK2RhmvtErpkL.AqA==/\
             ZHU5OnRpbWVzdGFtcHUxMDoyMDI2LTExLTIzZQ=="
        );
    }

    #[test]
    fn launch_args_match_game_ts() {
        let ctx = GameLaunchContext {
            private_key: Zeroizing::new([0xaa; 32]),
            planet_id: "0x000000000000".into(),
            rpc_server_host: "odin-rpc-1.nine-chronicles.com".into(),
            rpc_server_port: 31238,
            genesis_block_path: "https://release.nine-chronicles.com/genesis-block-9c-main".into(),
            app_protocol_version: "200510/AB2da…/MEQ…/ZHU5…".into(),
            planet_registry_url: "https://planets.nine-chronicles.com/planets/".into(),
            language: "en".into(),
        };
        let args = build_launch_args(&ctx);
        assert!(!args.iter().any(|arg| arg.contains("private-key")));
        assert_eq!(args[0], "--rpc-client");
        assert_eq!(args[1], "--rpc-server-host=odin-rpc-1.nine-chronicles.com");
        assert_eq!(args[2], "--rpc-server-port=31238");
        assert_eq!(args[3], "--selected-planet-id=0x000000000000");
        assert_eq!(args[4], "--genesis-block-path=https://release.nine-chronicles.com/genesis-block-9c-main");
        assert_eq!(args[5], "--language=en");
        assert!(args[6].starts_with("--app-protocol-version=200510/"));
        assert_eq!(args[7], "--planet-registry-url=https://planets.nine-chronicles.com/planets/");

        let legacy = build_legacy_launch_args(&ctx, &"aa".repeat(32));
        assert_eq!(legacy[0], format!("--private-key={}", "aa".repeat(32)));
    }

    #[test]
    fn detects_stdin_flag_in_mono_and_il2cpp_encodings() {
        let utf8 = b"private-key-stdin";
        let utf16: Vec<u8> = "private-key-stdin"
            .encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        assert!(contains_bytes(b"xxprivate-key-stdinxx", utf8));
        assert!(contains_bytes(&utf16, &utf16));
        assert!(!contains_bytes(b"--private-key=abc", utf8));

        let dir = std::env::temp_dir().join(format!(
            "nc-game-capability-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let managed = dir.join("NineChronicles_Data/Managed");
        std::fs::create_dir_all(&managed).unwrap();
        std::fs::write(managed.join("Nekoyume.dll"), b"no flag here").unwrap();
        assert!(!client_supports_stdin_key_in(&dir));
        std::fs::write(managed.join("Nekoyume.dll"), &utf16).unwrap();
        assert!(client_supports_stdin_key_in(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn wait_non_dumpable_rejects_dumpable_child() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }

        let mut child = std::process::Command::new("sleep")
            .arg("2")
            .spawn()
            .unwrap();
        let pid = child.id();
        assert!(!wait_non_dumpable(pid, Duration::from_millis(200)).await);
        let _ = child.kill();
        let _ = child.wait();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn wait_non_dumpable_accepts_hardened_child() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }

        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }

        let mut child = std::process::Command::new("python3")
            .arg("-c")
            .arg("import ctypes,time; ctypes.CDLL('libc.so.6').prctl(4,0,0,0,0); time.sleep(2)")
            .spawn()
            .unwrap();
        let pid = child.id();
        assert!(wait_non_dumpable(pid, Duration::from_secs(2)).await);
        let _ = child.kill();
        let _ = child.wait();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn writes_exactly_32_key_bytes_to_stdin() {
        let dir = std::env::temp_dir().join(format!(
            "nc-game-launch-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("key.bin");
        let key = [0x42u8; 32];

        let mut command = tokio::process::Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!("head -c 32 > '{}'", out.display()))
            .stdin(Stdio::piped());
        let mut child = command.spawn().unwrap();

        write_private_key(&mut child, &key).await.unwrap();
        assert!(child.wait().await.unwrap().success());

        assert_eq!(std::fs::read(&out).unwrap(), key);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn url_helpers() {
        assert_eq!(url_host("https://odin-rpc-1.nine-chronicles.com/graphql").unwrap(),
            "odin-rpc-1.nine-chronicles.com");
        assert_eq!(grpc_port("http://odin-rpc-1.nine-chronicles.com:31238").unwrap(), 31238);
        assert!(grpc_port("http://host-sem-porta").is_err());
    }

    #[test]
    fn channels_parse() {
        assert_eq!(Channel::from_str("main").unwrap(), Channel::Main);
        assert_eq!(Channel::from_str("PREVIEW").unwrap(), Channel::Preview);
        assert!(Channel::from_str("nope").is_err());
        assert_eq!(Channel::Main.netenv(), "main");
    }

    #[test]
    fn current_os_file_matches_platform() {
        let manifest: LatestManifest = serde_json::from_str(
            r#"{"version":1,"files":[
                {"path":"1/Windows.zip","os":"Windows","size":1},
                {"path":"1/macOS.tar.gz","os":"macOS","size":1},
                {"path":"1/Linux.tar.gz","os":"Linux","size":1}
            ]}"#,
        )
        .unwrap();
        let file = manifest.current_os_file().expect("arquivo do SO atual");
        if cfg!(target_os = "windows") {
            assert_eq!(file.os, "Windows");
            assert!(file.path.ends_with(".zip"));
        } else if cfg!(target_os = "macos") {
            assert_eq!(file.os, "macOS");
            assert!(file.path.ends_with(".tar.gz"));
        } else {
            assert_eq!(file.os, "Linux");
            assert!(file.path.ends_with(".tar.gz"));
        }
    }

    #[test]
    fn extract_zip_keeps_layout_and_rejects_traversal() {
        use std::io::Write as _;
        let tmp = std::env::temp_dir().join(format!("ncl-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let zip_path = tmp.join("player.zip");
        {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(0o4755);
            zw.start_file("NineChronicles.exe", opts).unwrap();
            zw.write_all(b"exe").unwrap();
            zw.start_file("NineChronicles_Data/app.info", opts).unwrap();
            zw.write_all(b"data").unwrap();
            zw.start_file("../escape.txt", opts).unwrap();
            zw.write_all(b"evil").unwrap();
            zw.finish().unwrap();
        }
        let dest = tmp.join("out");
        std::fs::create_dir_all(&dest).unwrap();
        assert!(extract_zip(&zip_path, &dest).is_err());
        assert!(dest.join("NineChronicles.exe").is_file());
        assert!(dest.join("NineChronicles_Data/app.info").is_file());
        assert!(!tmp.join("escape.txt").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dest.join("NineChronicles.exe"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o7000, 0, "SUID/SGID/sticky preservado: {mode:o}");
            assert_ne!(mode & 0o100, 0, "bit de execução perdido: {mode:o}");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn extract_tar_gz_strips_suid_and_keeps_exec() {
        let tmp = std::env::temp_dir().join(format!("ncl-tar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let tar_path = tmp.join("player.tar.gz");
        {
            let file = std::fs::File::create(&tar_path).unwrap();
            let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(gz);
            let mut header = tar::Header::new_gnu();
            header.set_size(3);
            header.set_mode(0o4755);
            header.set_cksum();
            builder
                .append_data(&mut header, "NineChronicles", &b"exe"[..])
                .unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        let dest = tmp.join("out");
        std::fs::create_dir_all(&dest).unwrap();
        extract_tar_gz(&tar_path, &dest).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dest.join("NineChronicles"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o7000, 0, "SUID/SGID/sticky preservado: {mode:o}");
            assert_ne!(mode & 0o100, 0, "bit de execução perdido: {mode:o}");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn download_size_policy_prefers_content_length() {
        assert!(verify_download_size(100, 100, 100).is_ok());
        // manifest oficial repete o size das 3 plataformas: CDN manda
        assert!(verify_download_size(100, 100, 90).is_ok());
        assert!(verify_download_size(100, 0, 100).is_ok());
        assert!(verify_download_size(90, 100, 100).is_err());
        // sem Content-Length, o manifest é a única referência
        assert!(verify_download_size(90, 0, 100).is_err());
    }

    #[test]
    fn tar_path_check_rejects_parent_and_absolute() {
        assert!(is_suspicious_tar_path(std::path::Path::new("../escape.txt")));
        assert!(is_suspicious_tar_path(std::path::Path::new("/etc/passwd")));
        assert!(!is_suspicious_tar_path(std::path::Path::new(
            "NineChronicles.app/Contents/MacOS/NineChronicles"
        )));
    }

    #[test]
    fn extract_tar_gz_rejects_symlink_escape() {
        let tmp = std::env::temp_dir().join(format!("ncl-tar-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let tar_path = tmp.join("player.tar.gz");
        {
            let file = std::fs::File::create(&tar_path).unwrap();
            let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(gz);
            let mut link = tar::Header::new_gnu();
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_size(0);
            link.set_mode(0o777);
            builder.append_link(&mut link, "link", "..").unwrap();
            let mut header = tar::Header::new_gnu();
            header.set_size(4);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "link/escape.txt", &b"evil"[..])
                .unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        let dest = tmp.join("out");
        std::fs::create_dir_all(&dest).unwrap();
        assert!(extract_tar_gz(&tar_path, &dest).is_err());
        assert!(!tmp.join("escape.txt").exists());
        let _ = std::fs::remove_dir_all(&tmp);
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
