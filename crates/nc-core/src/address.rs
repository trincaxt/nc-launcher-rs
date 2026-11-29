//! Address Libplanet 5.x (esquema Ethereum) + EIP-55 com variante de chainId —
//! port de `src/utils/eip55.ts` do launcher original (inclui o EIP-1191 opcional
//! que o TS implementou e o `verify()`).

use k256::ecdsa::SigningKey;
use sha3::{Digest, Keccak256};

/// Endereço de 20 bytes derivado da chave privada:
/// `keccak256(pubkey_não_comprimida_sem_prefixo_0x04)[12..32]`.
pub fn derive_address(private_key: &SigningKey) -> [u8; 20] {
    let point = private_key.verifying_key().to_encoded_point(false);
    let digest = Keccak256::digest(&point.as_bytes()[1..]);
    let mut out = [0u8; 20];
    out.copy_from_slice(&digest[12..32]);
    out
}

/// Hex checksummed EIP-55 — port exato do `encodeInternal` de eip55.ts
/// (com a variante EIP-1191 de chainId que o TS também implementa).
pub fn checksummed(address: &str, chain_id: Option<u32>) -> anyhow::Result<String> {
    if let Some(chain_id) = chain_id {
        if chain_id == 0 {
            anyhow::bail!("Bad chainId");
        }
    }
    let parsed = get_hex(address).ok_or_else(|| anyhow::anyhow!("Bad address"))?;
    let address_hex = parsed.to_ascii_lowercase();

    let for_hash = match chain_id {
        Some(id) => format!("{id}0x{address_hex}"),
        None => address_hex.clone(),
    };
    let checksum = Keccak256::digest(for_hash.as_bytes());

    let mut out = String::with_capacity(42);
    out.push('0');
    out.push('x');
    for (i, byte) in checksum.iter().take(20).enumerate() {
        let ha = address_hex.as_bytes()[2 * i] as char;
        let hb = address_hex.as_bytes()[2 * i + 1] as char;
        // mesma aritmética do TS: nibble alto → 1º char, nibble baixo → 2º char
        out.push(if (*byte & 0xf0) >= 0x80 {
            ha.to_ascii_uppercase()
        } else {
            ha
        });
        out.push(if (*byte & 0x0f) >= 0x08 {
            hb.to_ascii_uppercase()
        } else {
            hb
        });
    }
    Ok(out)
}

/// `verify` de eip55.ts: prefixo 0x + checksum bate (ou todo minúsculo/maiúsculo
/// quando `allow_one_case`).
pub fn verify(address: &str, allow_one_case: bool, chain_id: Option<u32>) -> bool {
    if let Some(chain_id) = chain_id {
        if chain_id == 0 {
            return false;
        }
    }
    let Some(parsed) = get_hex(address) else {
        return false;
    };
    let one_case = parsed == parsed.to_ascii_lowercase() || parsed == parsed.to_ascii_uppercase();
    address.starts_with("0x")
        && ((allow_one_case && one_case) || checksummed(address, chain_id).map(|c| c == address).unwrap_or(false))
}

fn get_hex(address: &str) -> Option<String> {
    let t = address.trim();
    let hex_part = t.strip_prefix("0x").unwrap_or(t);
    (hex_part.len() == 40 && hex_part.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| hex_part.to_string())
}

/// Hex minúsculo sem 0x (o transferAsset do TS usa `recipient.replace("0x", "")`).
pub fn without_prefix(address: &str) -> String {
    address.trim().strip_prefix("0x").unwrap_or(address.trim()).to_string()
}

pub fn with_prefix(address: &str) -> String {
    let t = address.trim();
    if t.is_empty() {
        String::new()
    } else if t.to_ascii_lowercase().starts_with("0x") {
        t.to_string()
    } else {
        format!("0x{t}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k256::ecdsa::SigningKey;

    fn test_key() -> SigningKey {
        let seed: Vec<u8> = (1u8..=32).collect();
        SigningKey::from_slice(&seed).unwrap()
    }

    #[test]
    fn derives_frozen_address() {
        let key = test_key();
        let addr = derive_address(&key);
        assert_eq!(
            hex::encode(addr),
            "6370ef2f4db3611d657b90667de398a2cc2a370c"
        );
    }

    /// Vetores canônicos do EIP-55 (os mesmos casos que o `__tests__/eip55.test.ts`
    /// do launcher valida contra a implementação de referência).
    #[test]
    fn eip55_matches_spec_vectors() {
        assert_eq!(
            checksummed("0x52908400098527886E0F7030069857D2E4169EE7", None).unwrap(),
            "0x52908400098527886E0F7030069857D2E4169EE7"
        );
        assert_eq!(
            checksummed("0x5aaeb6053f3e94c9b9a09f33669435e7ef1beaed", None).unwrap(),
            "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"
        );
        assert_eq!(
            checksummed("0xfb6916095ca1df60bb79ce92ce3ea74c37c5d359", None).unwrap(),
            "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359"
        );
        assert_eq!(
            checksummed("0xdbf03b407c01e7cd3cbea99509d93f8dddc8c6fb", None).unwrap(),
            "0xdbF03B407c01E7cD3CBea99509d93f8DDDC8C6FB"
        );
        assert_eq!(
            checksummed("0xd1220a0cf47c7b9be7a2e6ba89f429762e7b9adb", None).unwrap(),
            "0xD1220A0cf47c7B9Be7A2E6BA89F429762e7b9aDb"
        );
        // all-lower: não é a forma checksummed, mas verify(allOneCase) aceita
        assert!(verify("0xde709f2102306220921060314725629080e2fb77", true, None));
        // sem checksum e sem one-case → verify falha
        assert!(!verify("0x5aaeb6053f3e94c9b9a09f33669435e7ef1beaed", false, None));
        // checksum correto → verify passa
        assert!(verify("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed", false, None));
    }
}
