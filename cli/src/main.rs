//! `nc-launcher` CLI — P0 do nc-launcher-rs.
//!
//! keys (create/import/list/unlock) · tip · balance · send · confirm
//! O `send` assina e TRANSMITE de verdade (NCG sai da conta). Dry-run:
//! `send --dry-run` imprime o unsigned tx sem transmitir.

use anyhow::{anyhow, bail, Result};
use k256::ecdsa::SigningKey;
use std::io::Read;

const USAGE: &str = "\
nc-launcher — Nine Chronicles launcher em Rust (port GPL-3.0 de planetarium/9c-launcher)

  keys create --pass-env                  cria chave (Web3 Secret Storage, pbkdf2 c=10240)
  keys import <arquivo.json>              importa keystore v3 (valida schema como o TS)
  keys list                               lista chaves
  keys unlock <address> --pass-env        desbloqueia e mostra address/public key
  tip [--endpoint U | --planet N]         bloco atual do nó
  balance <address> [--endpoint|--planet] balance NCG
  send <recipient> <amount> [memo] --pass-env [--dry-run]
                                          transfere NCG (GASTA DE VERDADE sem --dry-run)
  confirm <txId> [--timeout SEG]          acompanha o resultado de uma TX

 Senha nunca vai por argumento: CC_LAUNCHER_PASSWORD.
 Sem --endpoint/--planet: manifest oficial (planets.nine-chronicles.com).
";

fn main() -> std::process::ExitCode {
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

async fn resolve_endpoint(opts: &std::collections::HashMap<String, String>) -> Result<String> {
    if let Some(ep) = opts.get("endpoint") {
        return Ok(ep.clone());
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
    let _ = opts;
    std::env::var("CC_LAUNCHER_PASSWORD")
        .map_err(|_| anyhow!("defina CC_LAUNCHER_PASSWORD (a senha não vai por argumento)"))
}

async fn dispatch(args: &[String]) -> Result<i32> {
    match args[0].as_str() {
        "--help" | "-h" | "help" => {
            print!("{USAGE}");
            Ok(0)
        }
        "keys" => run_keys(args),
        "tip" => {
            let opts = parse_opts(args);
            let endpoint = resolve_endpoint(&opts).await?;
            let gql = nc_core::graphql::GraphQLClient::new(&endpoint)?;
            let tip = gql.get_tip().await?;
            println!("tip: {tip}  ({endpoint})");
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
    let amount = positional[1];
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
                amount,
                memo,
            )
            .await?;
        println!("\nDRY-RUN — unsigned tx ({} bytes):", unsigned.len() / 2);
        println!("  {}…", &unsigned[..unsigned.len().min(48)]);
        println!("sem --dry-run: assina, injeta updated addresses e TRANSMITE.");
        return Ok(0);
    }

    let tx_id = nc_wallet::transfer_asset(&gql, &key, recipient, amount, memo).await?;
    println!("TX transmitida: {tx_id}");
    println!("acompanhe com: nc-launcher confirm {tx_id}");
    Ok(0)
}
