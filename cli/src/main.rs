//! `nc-launcher` CLI — P0 do nc-launcher-rs.
//!
//! keys (create/import/list/unlock) · tip · balance · send · confirm
//! O `send` assina e TRANSMITE de verdade (NCG sai da conta). Dry-run:
//! `send --dry-run` imprime o unsigned tx sem transmitir.

use anyhow::{anyhow, bail, Result};
use k256::ecdsa::SigningKey;

const USAGE: &str = "\
nc-launcher — Nine Chronicles launcher em Rust (port GPL-3.0 de planetarium/9c-launcher)

  keys create                             cria chave (Web3 Secret Storage, pbkdf2 c=10240)
  keys import <arquivo.json>              importa keystore v3 (valida schema como o TS)
  keys list                               lista chaves
  keys unlock <address>                   desbloqueia e mostra address/public key
  tip [--endpoint U | --planet N]         bloco atual do nó
  balance <address> [--endpoint|--planet] balance NCG
  send <recipient> <amount> [memo] [--dry-run]
                                          transfere NCG (GASTA DE VERDADE sem --dry-run)
  confirm <txId> [--timeout SEG]          acompanha o resultado de uma TX

 Senha via stdin (ex: printf '%s\\n' ... | nc-launcher ...) ou NC_LAUNCHER_PASSWORD (nunca por argumento).
 Sem --endpoint/--planet: manifest oficial (planets.nine-chronicles.com).
";

/// Linux: mesma proteção do app — a chave desbloqueada não fica legível em
/// /proc/<pid>/{maps,mem,environ} para outros processos do mesmo UID.
#[cfg(target_os = "linux")]
fn harden_process() {
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
    }
}

#[cfg(not(target_os = "linux"))]
fn harden_process() {}

fn main() -> std::process::ExitCode {
    harden_process();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print!("{USAGE}");
        return std::process::ExitCode::from(2);
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("runtime: {e}");
            return std::process::ExitCode::from(1);
        }
    };
    match runtime.block_on(dispatch(&args)) {
        Ok(code) => std::process::ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("erro: {e:#}");
            std::process::ExitCode::from(1)
        }
    }
}

fn parse_opts(args: &[String]) -> std::collections::HashMap<String, String> {
    let mut opts = std::collections::HashMap::new();
    let mut i = 1; // args[0] é o subcomando
    while i < args.len() {
        if let Some(key) = args[i].strip_prefix("--") {
            if i + 1 < args.len() && !args[i + 1].starts_with("--") {
                opts.insert(key.to_string(), args[i + 1].clone());
                i += 2;
            } else {
                opts.insert(key.to_string(), "true".into());
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    opts
}

/// Ordem: --endpoint explícito → nó salvo no config → --planet no manifest → primeiro do manifest.
async fn resolve_endpoint(opts: &std::collections::HashMap<String, String>) -> Result<String> {
    if let Some(ep) = opts.get("endpoint") {
        return Ok(ep.clone());
    }
    let config = nc_core::config::load();
    if let Some(saved) = config.selected_endpoint {
        return Ok(saved);
    }
    let nodes = nc_core::manifest::get_nodes().await?;
    let nodes = match opts.get("planet") {
        Some(p) => {
            let filtered: Vec<_> = nodes
                .into_iter()
                .filter(|n| n.name.to_ascii_lowercase().starts_with(&p.to_ascii_lowercase()))
                .collect();
            if filtered.is_empty() {
                bail!("nenhum planeta '{p}' no manifest");
            }
            filtered
        }
        None => nodes,
    };
    Ok(nodes[0].gql_endpoint.clone())
}

fn password(opts: &std::collections::HashMap<String, String>) -> Result<String> {
    use std::io::{BufRead, IsTerminal};
    let _ = opts;
    if !std::io::stdin().is_terminal() {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]).to_string();
        if !trimmed.is_empty() {
            return Ok(trimmed);
        }
    }
    std::env::var("NC_LAUNCHER_PASSWORD")
        .or_else(|_| std::env::var("CC_LAUNCHER_PASSWORD"))
        .map_err(|_| {
            anyhow!("envie a senha via stdin (pipe) ou defina NC_LAUNCHER_PASSWORD (nunca passe por argumento)")
        })
}

async fn dispatch(args: &[String]) -> Result<i32> {
    match args[0].as_str() {
        "--help" | "-h" | "help" => {
            print!("{USAGE}");
            Ok(0)
        }
        "keys" => run_keys(args),
        "nodes" => run_nodes(args).await,
        "game" => run_game(args).await,
        "tip" => {
            let opts = parse_opts(args);
            // --endpoint fixo desativa o failover; senão, gira pelos nós
            match opts.get("endpoint") {
                Some(endpoint) => {
                    let gql = nc_core::graphql::GraphQLClient::new(endpoint)?;
                    let tip = gql.get_tip().await?;
                    println!("tip: {tip}  ({endpoint})");
                }
                None => {
                    let (tip, endpoint) = nc_core::nodes::with_failover(|c| async move { c.get_tip().await }).await?;
                    nc_core::nodes::remember_working(&endpoint);
                    println!("tip: {tip}  ({endpoint})");
                }
            }
            Ok(0)
        }
        "balance" => {
            let opts = parse_opts(args);
            let address = args
                .get(1)
                .filter(|a| !a.starts_with("--"))
                .ok_or_else(|| anyhow!("uso: balance <address>"))?;
            let endpoint = resolve_endpoint(&opts).await?;
            let gql = nc_core::graphql::GraphQLClient::new(&endpoint)?;
            let balance = nc_wallet::get_balance(&gql, address).await?;
            println!("{balance} NCG  ({address})");
            Ok(0)
        }
        "send" => run_send(args).await,
        "confirm" => {
            let opts = parse_opts(args);
            let tx_id = args
                .get(1)
                .filter(|a| !a.starts_with("--"))
                .ok_or_else(|| anyhow!("uso: confirm <txId> [--timeout SEG]"))?;
            let endpoint = resolve_endpoint(&opts).await?;
            let gql = nc_core::graphql::GraphQLClient::new(&endpoint)?;
            let timeout = opts.get("timeout").and_then(|v| v.parse().ok());
            match nc_wallet::confirm(&gql, tx_id, timeout).await? {
                nc_wallet::TxOutcome::Success { block_index, .. } => {
                    println!("SUCCESS  block {block_index}");
                    Ok(0)
                }
                nc_wallet::TxOutcome::Failure { block_index, .. } => {
                    println!("FAILURE  block {block_index}");
                    Ok(1)
                }
                nc_wallet::TxOutcome::Timeout { .. } => {
                    println!("TIMEOUT — a TX pode ainda estar no mempool");
                    Ok(1)
                }
            }
        }
        other => bail!("comando desconhecido: {other}\n{USAGE}"),
    }
}

/// `nodes list|use|add|remove` — o seletor de nós (dropdown da UI do P1).
async fn run_nodes(args: &[String]) -> Result<i32> {
    match args.get(1).map(String::as_str) {
        Some("list") | None => {
            let config = nc_core::config::load();
            let selected = config.selected_endpoint.as_deref();
            let health = nc_core::nodes::health_check_all().await;
            if health.is_empty() {
                bail!("nenhum nó conhecido (manifest inacessível e sem custom)");
            }
            println!(
                "{:<38} {:>6}  {:>12}  {}",
                "endpoint", "ms", "tip", "notas"
            );
            // stale é POR PLANET (chains diferentes têm tips incomparáveis)
            let best_tip_by_chain: std::collections::HashMap<i32, i64> = health
                .iter()
                .filter(|h| h.ok)
                .fold(std::collections::HashMap::new(), |mut acc, h| {
                    let tip = h.tip.unwrap_or(0);
                    acc.entry(h.entry.chain_id)
                        .and_modify(|best| if tip > *best { *best = tip })
                        .or_insert(tip);
                    acc
                });
            for h in &health {
                let stale = match h.tip {
                    Some(tip)
                        if best_tip_by_chain.get(&h.entry.chain_id).copied().unwrap_or(tip) - tip
                            > nc_core::nodes::STALE_TOLERANCE_BLOCKS =>
                    {
                        " ⚠ stale"
                    }
                    Some(_) => "",
                    None => " ✗",
                };
                println!(
                    "{:<38} {:>6}  {:>12}  {}{}{}{}",
                    h.entry.endpoint,
                    h.latency_ms.map(|ms| ms.to_string()).unwrap_or_else(|| "-".into()),
                    h.tip.map(|t| t.to_string()).unwrap_or_else(|| "-".into()),
                    if selected == Some(h.entry.endpoint.as_str()) { "[em uso] " } else { "" },
                    if h.entry.custom { "[custom] " } else { "" },
                    stale,
                    h.error.as_deref().unwrap_or(""),
                );
            }
            Ok(0)
        }
        Some("use") => {
            let endpoint = args
                .get(2)
                .ok_or_else(|| anyhow!("uso: nodes use <endpoint>"))?;
            let entry = nc_core::config::select_node(endpoint)?;
            println!("selecionado: {}  ({})", entry.endpoint, endpoint);
            println!("failover em caso de falha: selecionado → mesmo planeta → resto");
            Ok(0)
        }
        Some("add") => {
            // nodes add <endpoint> [nome] [chainId]
            let endpoint = args
                .get(2)
                .ok_or_else(|| anyhow!("uso: nodes add <endpoint> [nome] [chainId]"))?;
            let name = args.get(3).cloned().unwrap_or_else(|| "custom".into());
            let chain_id: i32 = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(-1);
            let entry = nc_core::config::add_custom_node(&name, endpoint, chain_id)?;
            println!("adicionado: {}  ({})", entry.name, entry.endpoint);
            println!("use com: nc-launcher nodes use {endpoint}");
            Ok(0)
        }
        Some("remove") => {
            let endpoint = args
                .get(2)
                .ok_or_else(|| anyhow!("uso: nodes remove <endpoint>"))?;
            let mut config = nc_core::config::load();
            let before = config.custom_nodes.len();
            config.custom_nodes.retain(|n| n.endpoint.as_str() != endpoint);
            let removed = before != config.custom_nodes.len();
            if config.selected_endpoint.as_deref() == Some(endpoint) {
                config.selected_endpoint = None;
            }
            nc_core::config::save(&config)?;
            if removed {
                println!("removido: {endpoint}");
            } else {
                println!("não estava na lista (só custom nodes são removíveis)");
            }
            Ok(0)
        }
        Some(other) => bail!("subcomando de nodes desconhecido: {other}"),
    }
}

/// `game check|update|launch|status` — o game manager (P1).
async fn run_game(args: &[String]) -> Result<i32> {
    let opts = parse_opts(args);
    let channel = nc_game::Channel::from_str(opts.get("channel").map(String::as_str).unwrap_or("main"))?;

    match args.get(1).map(String::as_str) {
        Some("check") | None => {
            let manifest = nc_game::fetch_latest(channel, opts.get("base").map(String::as_str)).await?;
            let local = nc_game::read_local_version(channel)?;
            let local_v = local.as_ref().map(|v| v.version).unwrap_or(0);
            println!("canal:      {}", channel.netenv());
            println!("remote:     v{}  (commit {}, {})", manifest.version,
                manifest.commit_hash.as_deref().unwrap_or("-"),
                manifest.timestamp.as_deref().unwrap_or("-"));
            match local {
                Some(v) => println!("local:      v{}", v.version),
                None => println!("local:      não instalado"),
            }
            if manifest.version > local_v {
                println!("status:     UPDATE disponível ({} Linux.tar.gz)",
                    manifest.linux_file().map(|f| format!("{:.1} GB", f.size as f64 / 1e9)).unwrap_or_default());
                Ok(2)
            } else {
                println!("status:     em dia");
                Ok(0)
            }
        }
        Some("update") => {
            let manifest = nc_game::fetch_latest(channel, opts.get("base").map(String::as_str)).await?;
            println!("baixando v{} ({} Linux.tar.gz)…",
                manifest.version,
                manifest.linux_file().map(|f| format!("{:.1}", f.size as f64 / 1e9)).unwrap_or_default());
            let last_pct = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let last_pct2 = last_pct.clone();
            let version = nc_game::update_player(channel, opts.get("base").map(String::as_str),
                &move |transferred, total| {
                    let pct = if total > 0 { transferred * 100 / total } else { 0 };
                    let prev = last_pct2.load(std::sync::atomic::Ordering::Relaxed);
                    if pct > prev && pct % 5 == 0 {
                        println!("  {}% ({}/{:.1} GB)", pct, transferred, total as f64 / 1e9);
                        last_pct2.store(pct, std::sync::atomic::Ordering::Relaxed);
                    }
                }).await?;
            println!("instalado v{} em {}", version, nc_game::player_dir(channel).display());
            println!("binário: {}", nc_game::game_binary(channel).display());
            Ok(0)
        }
        Some("launch") => {
            let args_extra: Vec<String> = args[2..]
                .iter()
                .filter(|a| !a.starts_with("--"))
                .cloned()
                .collect();
            let mut child = nc_game::launch(channel, &args_extra, None).await?;
            println!(
                "jogo lançado (pid {:?}) com args: {:?}",
                child.id(),
                if args_extra.is_empty() { "nenhum".to_string() } else { args_extra.join(" ") }
            );
            let _ = child.wait().await; // CLI espera o jogo fechar
            println!("jogo encerrado.");
            Ok(0)
        }
        Some("apv") => {
            let endpoint = resolve_endpoint(&opts).await?;
            let apv = nc_game::fetch_full_apv(&endpoint).await?;
            println!("APV do nó: {apv}");
            Ok(0)
        }
        Some(other) => bail!("subcomando de game desconhecido: {other} (check/update/launch/apv)"),
    }
}

fn run_keys(args: &[String]) -> Result<i32> {
    match args.get(1).map(String::as_str) {
        Some("create") => {
            let opts = parse_opts(args);
            let password = password(&opts)?;
            let params = nc_core::keystore::KdfParams::default();
            let (addr, path) = nc_core::keystore::create_key(&password, &params)?;
            println!("criada: {addr}");
            println!("arquivo: {}", path.display());
            println!("ATENÇÃO: a private key não é exibida nem recuperável — guarde a senha.");
            Ok(0)
        }
        Some("import") => {
            let path = args
                .get(2)
                .ok_or_else(|| anyhow!("uso: keys import <arquivo.json>"))?;
            let text = std::fs::read_to_string(path).map_err(|e| anyhow!("leitura: {e}"))?;
            let (addr, saved) = nc_core::keystore::import_keystore_json(&text)?;
            println!("importada: {addr}  ({})", saved.display());
            Ok(0)
        }
        Some("list") | None => {
            let keys = nc_core::keystore::list_keys();
            if keys.is_empty() {
                println!("nenhuma chave em {}", nc_core::keystore::keystore_dir().display());
                return Ok(0);
            }
            for (addr, path) in &keys {
                println!("{addr}  ({})", path.display());
            }
            Ok(0)
        }
        Some("unlock") => {
            let opts = parse_opts(args);
            let wanted = args
                .get(2)
                .ok_or_else(|| anyhow!("uso: keys unlock <address> --pass-env"))?;
            let password = password(&opts)?;
            let keys = nc_core::keystore::list_keys();
            let (_, path) = keys
                .iter()
                .find(|(addr, _)| addr.eq_ignore_ascii_case(wanted))
                .ok_or_else(|| anyhow!("chave não encontrada: {wanted}"))?;
            let bytes = nc_core::keystore::unlock_key(path, &password)?;
            let key = SigningKey::from_slice(&bytes)?;
            let addr20 = nc_core::address::derive_address(&key);
            println!(
                "desbloqueada: {}",
                nc_core::address::checksummed(&hex::encode(addr20), None)?
            );
            println!(
                "publicKey (comprimida): {}",
                hex::encode(nc_core::signer::compressed_public_key(&key))
            );
            Ok(0)
        }
        Some(other) => bail!("subcomando de keys desconhecido: {other}"),
    }
}

async fn run_send(args: &[String]) -> Result<i32> {
    let opts = parse_opts(args);
    let password = password(&opts)?;
    let positional: Vec<&String> = args[1..]
        .iter()
        .filter(|a| !a.starts_with("--"))
        .collect();
    if positional.len() < 2 {
        bail!("uso: send <recipient> <amount> [memo] --pass-env [--dry-run]");
    }
    let recipient = positional[0];
    let amount = nc_wallet::NcgAmount::parse(positional[1])?.to_decimal_string();
    let memo = positional.get(2).map(|s| s.as_str());
    let dry_run = opts.contains_key("dry-run");

    // desbloqueia a primeira chave que casar com --key (ou a única)
    let keys = nc_core::keystore::list_keys();
    let wanted = opts.get("key");
    let (_, path) = keys
        .iter()
        .find(|(addr, _)| wanted.map(|w| addr.eq_ignore_ascii_case(w)).unwrap_or(true))
        .ok_or_else(|| anyhow!("nenhuma chave no keystore"))?;
    let bytes = nc_core::keystore::unlock_key(path, &password)?;
    let key = SigningKey::from_slice(&bytes)?;

    let addr20 = nc_core::address::derive_address(&key);
    let sender = format!("0x{}", hex::encode(addr20));
    let endpoint = resolve_endpoint(&opts).await?;
    let gql = nc_core::graphql::GraphQLClient::new(&endpoint)?;

    let balance = nc_wallet::get_balance(&gql, &sender).await?;
    println!("de:     {sender}  ({balance} NCG)");
    println!("para:   {recipient}");
    println!("valor:  {amount} NCG");

    if dry_run {
        // dry-run: monta o unsigned tx e imprime, sem assinar/transmitir
        let pk_uncompressed = hex::encode(nc_core::signer::uncompressed_public_key(&key));
        let unsigned = gql
            .action_tx_transfer_asset(
                &pk_uncompressed,
                &hex::encode(addr20),
                &nc_core::address::without_prefix(recipient),
                &amount,
                memo,
            )
            .await?;
        println!("\nDRY-RUN — unsigned tx ({} bytes):", unsigned.len() / 2);
        println!("  {}…", &unsigned[..unsigned.len().min(48)]);
        println!("sem --dry-run: assina, injeta updated addresses e TRANSMITE.");
        return Ok(0);
    }

    let tx_id = nc_wallet::transfer_asset(&gql, &key, recipient, &amount, memo).await?;
    println!("TX transmitida: {tx_id}");
    println!("acompanhe com: nc-launcher confirm {tx_id}");
    Ok(0)
}
