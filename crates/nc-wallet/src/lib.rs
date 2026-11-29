//! nc-wallet — port de `src/stores/transfer.ts` do launcher original.
//!
//! Fluxo de transferAsset (paridade exata com transfer.ts):
//! 1. `actionTxQuery.transferAsset` (publicKey uncompressed, recipient sem 0x)
//! 2. `addUpdatedAddresses` — injeta 'u' com sender + recipient
//! 3. `signTransactionHex` — assina o dict bencodex sem 'S', adiciona 'S'
//! 4. `stageTransaction`
//! 5. `confirmTransaction` — poll de SUCCESS/FAILURE/INVALID/STAGING

use anyhow::{anyhow, bail, Result};
use k256::ecdsa::SigningKey;

use nc_core::{address, graphql::GraphQLClient, signer, tx};

/// Resultado de confirmação (paridade dos listeners de transfer.ts).
#[derive(Debug, Clone)]
pub enum TxOutcome {
    Success { block_index: i64, block_hash: Option<String> },
    Failure { block_index: i64, block_hash: Option<String> },
    Timeout { block_index: i64, block_hash: Option<String> },
}

/// Balance NCG do agente (goldBalance vem como decimal em string).
pub async fn get_balance(gql: &GraphQLClient, address: &str) -> Result<String> {
    if address.trim().is_empty() {
        bail!("Sender address is empty");
    }
    gql.get_gold_balance(address).await
}

/// Transferência NCG completa. `amount` é string decimal (ex.: "1.5").
/// Devolve o txId. NÃO confirma — usar `confirm`.
pub async fn transfer_asset(
    gql: &GraphQLClient,
    private_key: &SigningKey,
    recipient: &str,
    amount: &str,
    memo: Option<&str>,
) -> Result<String> {
    let recipient = address::without_prefix(recipient);
    if recipient.is_empty() {
        bail!("recipient vazio");
    }
    amount
        .trim()
        .parse::<f64>()
        .map_err(|_| anyhow!("amount inválido: '{amount}'"))?;

    let sender_addr20 = address::derive_address(private_key);
    let sender_no_0x = hex::encode(sender_addr20);
    let public_key_uncompressed = hex::encode(signer::uncompressed_public_key(private_key));

    // 1. unsigned tx da actionTxQuery
    let unsigned = gql
        .action_tx_transfer_asset(
            &public_key_uncompressed,
            &sender_no_0x,
            &recipient,
            amount,
            memo,
        )
        .await?;

    // 2. injeta updated addresses (sender + recipient, mesma ordem do TS)
    let with_updated = tx::add_updated_addresses(&unsigned, &[sender_addr20, parse_addr(&recipient)?])?;

    // 3+4. assina e transmite
    let signed = tx::sign_transaction_hex(&with_updated, private_key)?;
    gql.stage_transaction(&signed).await
}

/// `swapToWNCG`: transferAsset para o endereço da bridge com memo = recipient.
/// Default da bridge: `0x9093dd96c4bb6b44A9E0A522e2DE49641F146223` (transfer.ts).
pub async fn swap_to_wncg(
    gql: &GraphQLClient,
    private_key: &SigningKey,
    bridge_address: Option<&str>,
    amount: &str,
    recipient: &str,
) -> Result<String> {
    let bridge =
        bridge_address.unwrap_or("0x9093dd96c4bb6b44A9E0A522e2DE49641F146223");
    transfer_asset(gql, private_key, bridge, amount, Some(recipient)).await
}

/// `confirmTransaction`: poll de 1s com timeout em segundos (None = sem limite).
pub async fn confirm(
    gql: &GraphQLClient,
    tx_id: &str,
    timeout_secs: Option<u64>,
) -> Result<TxOutcome> {
    let started = std::time::Instant::now();
    loop {
        let result = gql.get_transaction_result(tx_id).await?;
        let status = result
            .get("txStatus")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let block_index = result.get("blockIndex").and_then(|v| v.as_i64()).unwrap_or(0);
        let block_hash = result
            .get("blockHash")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        match status.as_str() {
            "SUCCESS" => return Ok(TxOutcome::Success { block_index, block_hash }),
            "FAILURE" => return Ok(TxOutcome::Failure { block_index, block_hash }),
            "INVALID" | "STAGING" | "" => {
                if let Some(timeout) = timeout_secs {
                    if started.elapsed().as_secs() >= timeout {
                        return Ok(TxOutcome::Timeout { block_index, block_hash });
                    }
                }
            }
            other => bail!("Unknown transaction status: {other}"),
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

fn parse_addr(address: &str) -> Result<[u8; 20]> {
    let raw = hex::decode(address::without_prefix(address))
        .map_err(|e| anyhow!("endereço não é hex: {e}"))?;
    if raw.len() != 20 {
        bail!("endereço deve ter 20 bytes");
    }
    let mut out = [0u8; 20];
    out.copy_from_slice(&raw);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_recipient_and_bad_amount() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let gql = GraphQLClient::new("http://127.0.0.1:1").unwrap();
            let key = k256::ecdsa::SigningKey::from_slice(&[1u8; 32]).unwrap();
            assert!(transfer_asset(&gql, &key, "", "1", None).await.is_err());
            assert!(transfer_asset(&gql, &key, "0xabcdef", "abc", None).await.is_err());
        });
    }
}
