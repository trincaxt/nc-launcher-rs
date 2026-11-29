//! Transações — port de `src/utils/sign.ts` do launcher original:
//! `signTransactionHex` e `addUpdatedAddressesToTransactionHex` sobre o codec
//! Bencodex. Chaves do dict de transação Libplanet: 'S' (0x53) = assinatura,
//! 'u' (0x75) = updated addresses.

use anyhow::{bail, Context, Result};
use k256::ecdsa::SigningKey;

use crate::bencodex::{decode_hex, encode_hex, BKey, BValue};
use crate::signer;

const SIGNATURE_KEY: u8 = 0x53; // 'S'
const UPDATED_ADDRESSES_KEY: u8 = 0x75; // 'u'

/// `addUpdatedAddressesToTransactionHex`: injeta/atualiza a chave 'u' do dict
/// com os endereços atualizados (bytes de 20 cada). No transfer, sender +
/// recipient (mesma ordem de transfer.ts).
pub fn add_updated_addresses(tx_hex: &str, addresses: &[[u8; 20]]) -> Result<String> {
    let dict = decode_hex(tx_hex).context("unsignedTransaction não é bencodex válido")?;
    let entries = dict
        .as_dict()
        .ok_or_else(|| anyhow::anyhow!("transação não é um dicionário"))?
        .clone();

    let updated: BValue = BValue::List(
        addresses
            .iter()
            .map(|a| BValue::Bytes(a.to_vec()))
            .collect(),
    );
    let mut new_entries: Vec<(BKey, BValue)> = entries
        .into_iter()
        .filter(|(k, _)| *k != BKey::Binary(vec![UPDATED_ADDRESSES_KEY]))
        .collect();
    new_entries.push((BKey::Binary(vec![UPDATED_ADDRESSES_KEY]), updated));

    Ok(encode_hex(&BValue::Dict(new_entries)))
}

/// `signTransactionHex`: decodifica o dict, recusa transação já assinada,
/// assina o encoding Bencodex dos bytes SEM a chave 'S', re-adiciona 'S' →
/// re-encoda. Mesmo fluxo de sign.ts.
pub fn sign_transaction_hex(tx_hex: &str, private_key: &SigningKey) -> Result<String> {
    let dict = decode_hex(tx_hex).context("transação não é bencodex válido")?;
    let entries = dict
        .as_dict()
        .ok_or_else(|| anyhow::anyhow!("transação não é um dicionário"))?
        .clone();

    if entries.iter().any(|(k, _)| *k == BKey::Binary(vec![SIGNATURE_KEY])) {
        bail!("Already signed.");
    }

    // a assinatura cobre o encoding do dict SEM 'S'
    let unsigned_bytes = crate::bencodex::encode(&BValue::Dict(entries.clone()));
    let signature = signer::sign(private_key, &unsigned_bytes)?;

    let mut new_entries = entries;
    new_entries.push((BKey::Binary(vec![SIGNATURE_KEY]), BValue::Bytes(signature)));
    Ok(encode_hex(&BValue::Dict(new_entries)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_key() -> SigningKey {
        let seed: Vec<u8> = (1u8..=32).collect();
        SigningKey::from_slice(&seed).unwrap()
    }

    /// Transação sintética no formato Libplanet (keys binárias de 1 char).
    fn unsigned_tx_hex() -> String {
        let dict = BValue::Dict(vec![
            (BKey::Binary(b"N".to_vec()), BValue::Int(3)),      // nonce
            (BKey::Binary(b"G".to_vec()), BValue::Bytes(vec![0xaa; 20])), // genesis
            (BKey::Binary(b"P".to_vec()), BValue::Bytes(vec![0x02; 33])), // pubkey
            (
                BKey::Binary(b"A".to_vec()),
                BValue::Text("daily_reward7()".into()),
            ),
        ]);
        encode_hex(&dict)
    }

    #[test]
    fn sign_adds_signature_key_and_verifies() {
        let key = test_key();
        let unsigned = unsigned_tx_hex();
        let signed_hex = sign_transaction_hex(&unsigned, &key).unwrap();
        let signed = decode_hex(&signed_hex).unwrap();

        let signature = signed.get_byte(SIGNATURE_KEY).expect("chave 'S' ausente");
        let sig_bytes = match signature {
            BValue::Bytes(b) => b.clone(),
             _ => panic!("'S' não é bytes"),
        };

        // a assinatura valida contra o encoding SEM 'S'
        let entries: Vec<(BKey, BValue)> = signed
            .as_dict()
            .unwrap()
            .iter()
            .filter(|(k, _)| *k != BKey::Binary(vec![SIGNATURE_KEY]))
            .cloned()
            .collect();
        let unsigned_bytes = crate::bencodex::encode(&BValue::Dict(entries));
        assert!(signer::verify(&key, &unsigned_bytes, &sig_bytes));
    }

    #[test]
    fn rejects_already_signed() {
        let key = test_key();
        let signed = sign_transaction_hex(&unsigned_tx_hex(), &key).unwrap();
        assert!(sign_transaction_hex(&signed, &key).is_err());
    }

    #[test]
    fn add_updated_addresses_replaces_u() {
        let unsigned = unsigned_tx_hex();
        let sender = [0x51u8; 20];
        let recipient = [0xefu8; 20];
        let updated_hex = add_updated_addresses(&unsigned, &[sender, recipient]).unwrap();
        let dict = decode_hex(&updated_hex).unwrap();

        match dict.get_byte(UPDATED_ADDRESSES_KEY) {
            Some(BValue::List(items)) => {
                assert_eq!(items.len(), 2);
                assert_eq!(items[0], BValue::Bytes(sender.to_vec()));
                assert_eq!(items[1], BValue::Bytes(recipient.to_vec()));
            }
            _ => panic!("chave 'u' ausente ou tipo errado"),
        }
    }
}
