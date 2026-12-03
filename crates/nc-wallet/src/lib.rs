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

/// NCG usa 18 casas decimais on-chain.
pub const NCG_DECIMALS: u32 = 18;
const NCG_SCALE: u128 = 1_000_000_000_000_000_000;

/// Valor NCG em unidades atômicas (10^-18), sem f64.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct NcgAmount(u128);

impl NcgAmount {
    /// Parse decimal exato: rejeita NaN/inf, negativos, expoentes e mais de 18 casas.
    pub fn parse(input: &str) -> Result<Self> {
        let s = input.trim();
        if s.is_empty() {
            bail!("amount vazio");
        }
        let s = s.strip_prefix('+').unwrap_or(s);
        if s.starts_with('-') {
            bail!("amount não pode ser negativo: '{input}'");
        }
        let (int_part, frac_part) = s.split_once('.').unwrap_or((s, ""));
        if int_part.is_empty() && frac_part.is_empty() {
            bail!("amount inválido: '{input}'");
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            bail!("amount inválido: '{input}'");
        }
        if frac_part.len() > NCG_DECIMALS as usize {
            bail!("amount com mais de {NCG_DECIMALS} casas decimais: '{input}'");
        }
        let int_val: u128 = if int_part.is_empty() {
            0
        } else {
            int_part
                .parse()
                .map_err(|_| anyhow!("amount grande demais: '{input}'"))?
        };
        let mut frac_val: u128 = if frac_part.is_empty() {
            0
        } else {
            frac_part
                .parse()
                .map_err(|_| anyhow!("amount inválido: '{input}'"))?
        };
        for _ in frac_part.len()..NCG_DECIMALS as usize {
            frac_val = frac_val
                .checked_mul(10)
                .ok_or_else(|| anyhow!("amount grande demais: '{input}'"))?;
        }
        let atomic = int_val
            .checked_mul(NCG_SCALE)
            .and_then(|v| v.checked_add(frac_val))
            .ok_or_else(|| anyhow!("amount grande demais: '{input}'"))?;
        Ok(Self(atomic))
    }

    pub fn atomic(self) -> u128 {
        self.0
    }

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }

    pub fn in_swap_range(self) -> bool {
        (BRIDGE_MIN_ATOMIC..=BRIDGE_MAX_ATOMIC).contains(&self.0)
    }

    /// Forma decimal canônica (sem expoente, sem zeros à direita).
    pub fn to_decimal_string(self) -> String {
        let int = self.0 / NCG_SCALE;
        let frac = self.0 % NCG_SCALE;
        if frac == 0 {
            return int.to_string();
        }
        let mut frac = format!("{frac:018}");
        while frac.ends_with('0') {
            frac.pop();
        }
        format!("{int}.{frac}")
    }

    /// Apenas para exibição/estimativa na UI — nunca para validar ou calcular.
    pub fn as_f64(self) -> f64 {
        self.0 as f64 / NCG_SCALE as f64
    }
}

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
    let amount = NcgAmount::parse(amount)?;
    if amount.is_zero() {
        bail!("valor deve ser maior que zero");
    }
    let amount = amount.to_decimal_string();

    let sender_addr20 = address::derive_address(private_key);
    let sender_no_0x = hex::encode(sender_addr20);
    let public_key_uncompressed = hex::encode(signer::uncompressed_public_key(private_key));

    // 1. unsigned tx da actionTxQuery
    let unsigned = gql
        .action_tx_transfer_asset(
            &public_key_uncompressed,
            &sender_no_0x,
            &recipient,
            &amount,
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
    let amount = NcgAmount::parse(amount)
        .map_err(|_| anyhow::Error::new(TransferError::AmountInvalid))?;
    if !amount.in_swap_range() {
        return Err(anyhow::Error::new(TransferError::OutOfSwapRange {
            min: BRIDGE_MIN,
            max: BRIDGE_MAX,
        }));
    }
    let amount = amount.to_decimal_string();
    let bridge =
        bridge_address.unwrap_or("0x9093dd96c4bb6b44A9E0A522e2DE49641F146223");
    transfer_asset(gql, private_key, bridge, &amount, Some(recipient)).await
}

/// Status do Mead Pledge do agente (`approved`, `patron_address`).
#[derive(Debug, Clone, serde::Serialize)]
pub struct PledgeStatus {
    pub approved: bool,
    pub patron_address: Option<String>,
}

/// Consulta se o agente já possui patron / pledge aprovado.
pub async fn get_pledge_status(gql: &GraphQLClient, address: &str) -> Result<PledgeStatus> {
    let addr_clean = address::without_prefix(address);
    if addr_clean.is_empty() {
        bail!("Address is empty");
    }
    let (approved, patron_address) = gql.get_pledge(&format!("0x{addr_clean}")).await?;
    Ok(PledgeStatus {
        approved,
        patron_address,
    })
}

/// Aprova um Mead Pledge pendente (`approvePledge` de `usePledge.ts`) e devolve o txId.
pub async fn approve_pledge(
    gql: &GraphQLClient,
    private_key: &SigningKey,
    patron_address: &str,
) -> Result<String> {
    let patron_clean = address::without_prefix(patron_address);
    if patron_clean.is_empty() {
        bail!("patronAddress vazio");
    }
    let public_key_uncompressed = hex::encode(signer::uncompressed_public_key(private_key));
    let unsigned = gql
        .action_tx_approve_pledge(&public_key_uncompressed, &format!("0x{patron_clean}"))
        .await?;
    let signed = tx::sign_transaction_hex(&unsigned, private_key)?;
    gql.stage_transaction(&signed).await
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
            for bad in ["NaN", "inf", "-inf", "-1", "0", "1e3", "1.0000000000000000001"] {
                assert!(
                    transfer_asset(&gql, &key, "0xabcdef", bad, None).await.is_err(),
                    "amount aceito: {bad}"
                );
            }
        });
    }

    #[test]
    fn amount_parsing_is_exact_and_rejects_non_finite() {
        assert_eq!(
            NcgAmount::parse("1.5").unwrap().atomic(),
            1_500_000_000_000_000_000
        );
        assert_eq!(NcgAmount::parse("0.000000000000000001").unwrap().atomic(), 1);
        assert_eq!(NcgAmount::parse("1.500").unwrap().to_decimal_string(), "1.5");
        assert_eq!(NcgAmount::parse("0001.0").unwrap().to_decimal_string(), "1");
        for bad in [
            "",
            "NaN",
            "inf",
            "-inf",
            "-1",
            "1e3",
            "1.2.3",
            "1.0000000000000000001",
            " 1 2 ",
        ] {
            assert!(NcgAmount::parse(bad).is_err(), "amount aceito: {bad}");
        }
    }
}

// ---------------------------------------------------------------------
// transferência interplanetária + swap WNCG (port de transfer.tsx/swap.tsx)
// ---------------------------------------------------------------------

pub const BRIDGE_MIN: u64 = 100;
pub const BRIDGE_MAX: u64 = 100_000;
const BRIDGE_MIN_ATOMIC: u128 = BRIDGE_MIN as u128 * NCG_SCALE;
const BRIDGE_MAX_ATOMIC: u128 = BRIDGE_MAX as u128 * NCG_SCALE;
const FIXED_THRESHOLD_ATOMIC: u128 = 1_000 * NCG_SCALE;
const SURCHARGE_THRESHOLD_ATOMIC: u128 = 10_000 * NCG_SCALE;
/// `SwapAddress` default de transfer.ts.
pub const WNCG_BRIDGE_ADDRESS: &str = "0x9093dd96c4bb6b44A9E0A522e2DE49641F146223";
/// Limite de memo do overlay oficial (0/80).
pub const MEMO_MAX: usize = 80;

/// Divisão com arredondamento para o inteiro mais próximo.
fn div_round(n: u128, d: u128) -> u128 {
    n / d + u128::from(n % d >= d.div_ceil(2))
}

/// Taxa da bridge: base 10 NCG (< 1000), 1% acima; surcharge 2% do que
/// exceder 10000. Port de bridgeFee.ts, em unidades atômicas.
pub fn swap_fee(amount: NcgAmount) -> NcgAmount {
    let base = if amount.atomic() < FIXED_THRESHOLD_ATOMIC {
        10 * NCG_SCALE
    } else {
        div_round(amount.atomic(), 100)
    };
    let surcharge = if amount.atomic() <= SURCHARGE_THRESHOLD_ATOMIC {
        0
    } else {
        div_round(
            amount
                .atomic()
                .saturating_sub(SURCHARGE_THRESHOLD_ATOMIC)
                .saturating_mul(2),
            100,
        )
    };
    NcgAmount(base + surcharge)
}

/// Estimativa NCG → WNCG (2 casas), como o campo do overlay de swap mostra.
pub fn ncg_to_wncg(amount: NcgAmount) -> NcgAmount {
    let net = amount.atomic().saturating_sub(swap_fee(amount).atomic());
    let cents = div_round(net, NCG_SCALE / 100);
    NcgAmount(cents * (NCG_SCALE / 100))
}

/// Erros de validação — cada um vira mensagem na UI.
#[derive(Debug, Clone)]
pub enum TransferError {
    BadAddress,
    SelfTransfer,
    MemoTooLong,
    AmountInvalid,
    AmountNotPositive,
    OutOfSwapRange { min: u64, max: u64 },
    NoBridge { target_planet_id: String },
}

impl std::error::Error for TransferError {}

impl std::fmt::Display for TransferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransferError::BadAddress => write!(f, "endereço inválido (verifique o checksum 0x… ou use todo minúsculo)"),
            TransferError::SelfTransfer => write!(f, "You can't transfer NCG to yourself."),
            TransferError::MemoTooLong => write!(f, "memo acima de {MEMO_MAX} caracteres"),
            TransferError::AmountInvalid => write!(f, "valor inválido (use decimal, ex.: 1.5)"),
            TransferError::AmountNotPositive => write!(f, "valor deve ser maior que zero"),
            TransferError::OutOfSwapRange { min, max } => {
                write!(f, "swap fora da faixa: mínimo {min} NCG, máximo {max} NCG")
            }
            TransferError::NoBridge { target_planet_id } => write!(
                f,
                "o planeta atual não tem bridge para {target_planet_id}"
            ),
        }
    }
}

/// `addressVerify(recipient, true)` — EIP-55 com allowOneCase (endereços 9C).
pub fn verify_9c_address(address: &str) -> bool {
    nc_core::address::verify(address, true, None)
}

/// `addressVerify` para o swap: endereço ETHEREUM (mesmo checksum EIP-55).
pub fn verify_eth_address(address: &str) -> bool {
    nc_core::address::verify(address, true, None)
}

/// Resolve o endereço do bridge do planeta ATUAL para o planeta de destino
/// (o mapa `bridges` do manifest do planeta atual). O `current_planet_id`
/// documenta a direção; o mapa já é do planeta atual.
pub fn resolve_bridge(
    _current_planet_id: &str,
    target_planet_id: &str,
    current_planet_bridges: &std::collections::HashMap<String, nc_core::manifest::BridgePair>,
) -> Result<String> {
    let pair = current_planet_bridges
        .get(target_planet_id)
        .ok_or_else(|| TransferError::NoBridge { target_planet_id: target_planet_id.to_string() })?;
    Ok(pair.agent.clone())
}

/// Transferência COMPLETA validada (Send other user), incluindo o roteamento
/// interplanetário do transfer.tsx: se destino ≠ planeta atual, o recipient
/// vira o bridge agent e o memo vira o destinatário final.
///
/// Devolve (recipient_final, memo_final, tx_id) para a UI mostrar o que saiu.
#[allow(clippy::too_many_arguments)]
pub async fn transfer_validated(
    gql: &GraphQLClient,
    private_key: &SigningKey,
    current_planet_id: &str,
    current_planet_bridges: &std::collections::HashMap<String, nc_core::manifest::BridgePair>,
    target_planet_id: &str,
    recipient: &str,
    amount: &str,
    memo: Option<&str>,
) -> Result<(String, String, String)> {
    let sender = format!("0x{}", hex::encode(nc_core::address::derive_address(private_key)));

    // validações na ordem do transfer.tsx
    if !verify_9c_address(recipient) {
        return Err(anyhow::Error::new(TransferError::BadAddress));
    }
    let amount = NcgAmount::parse(amount)
        .map_err(|_| anyhow::Error::new(TransferError::AmountInvalid))?;
    if amount.is_zero() {
        return Err(anyhow::Error::new(TransferError::AmountNotPositive));
    }
    let amount = amount.to_decimal_string();
    if let Some(m) = memo {
        if m.chars().count() > MEMO_MAX {
            return Err(anyhow::Error::new(TransferError::MemoTooLong));
        }
    }
    if nc_core::address::without_prefix(recipient)
        .eq_ignore_ascii_case(&nc_core::address::without_prefix(&sender))
    {
        return Err(anyhow::Error::new(TransferError::SelfTransfer));
    }

    // roteamento interplanetário
    let is_interplanetary = target_planet_id != current_planet_id;
    let (final_recipient, final_memo) = if is_interplanetary {
        let bridge = resolve_bridge(current_planet_id, target_planet_id, current_planet_bridges)?;
        // memo = destinatário FINAL (o bridge repassa); memo original é descartado
        // (paridade: finalMemo = recipient no TS)
        (bridge, recipient.to_string())
    } else {
        (recipient.to_string(), memo.unwrap_or("").to_string())
    };

    let tx_id = transfer_asset(
        gql,
        private_key,
        &final_recipient,
        &amount,
        if final_memo.is_empty() { None } else { Some(&final_memo) },
    )
    .await?;
    Ok((final_recipient, final_memo, tx_id))
}

#[cfg(test)]
mod bridge_tests {
    use super::*;
    use std::collections::HashMap;

    fn bridges() -> HashMap<String, nc_core::manifest::BridgePair> {
        let mut m = HashMap::new();
        m.insert(
            "0x000000000001".to_string(),
            nc_core::manifest::BridgePair {
                agent: "0x1c2ae97380CFB4F732049e454F6D9A25D4967c6f".into(),
                avatar: None,
            },
        );
        m
    }

    #[test]
    fn swap_fee_matches_bridgefee_ts() {
        let amount = |s: &str| NcgAmount::parse(s).unwrap();
        // base 10 se < 1000; 1% acima; surcharge 2% do excedente > 10000
        assert_eq!(swap_fee(amount("100")).to_decimal_string(), "10");
        assert_eq!(swap_fee(amount("999.99")).to_decimal_string(), "10");
        assert_eq!(swap_fee(amount("1000")).to_decimal_string(), "10");
        assert_eq!(swap_fee(amount("20000")).to_decimal_string(), "400"); // 200 + 2%×10000
        // NCG→WNCG desconta a taxa com 2 casas
        assert_eq!(ncg_to_wncg(amount("100")).to_decimal_string(), "90");
        // faixa exata, sem f64
        assert!(amount("100").in_swap_range());
        assert!(amount("100000").in_swap_range());
        assert!(!amount("99.999").in_swap_range());
        assert!(!amount("100000.000000000000000001").in_swap_range());
    }

    #[test]
    fn bridge_resolution_odin_to_heimdall() {
        let agent = resolve_bridge(
            "0x000000000000",
            "0x000000000001",
            &bridges(),
        )
        .unwrap();
        assert_eq!(agent, "0x1c2ae97380CFB4F732049e454F6D9A25D4967c6f");
        assert!(resolve_bridge("0x000000000000", "0x000000000002", &bridges()).is_err());
    }

    #[test]
    fn address_verification_9c_and_eth() {
        // 9C address checksummed
        assert!(verify_9c_address("0xF063d4E268b3Db820f8A7e60C35Ce8208816e285"));
        // all-lower com allowOneCase
        assert!(verify_9c_address("0xf063d4e268b3db820f8a7e60c35ce8208816e285"));
        // checksum errado → falha
        assert!(!verify_9c_address("0xF063d4E268b3Db820f8A7e60C35Ce8208816e286"));
        // ETH address do swap (mesmo algoritmo EIP-55)
        assert!(verify_eth_address("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"));
    }
}
