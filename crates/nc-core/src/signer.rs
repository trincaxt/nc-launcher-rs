//! Assinatura secp256k1 determinística (RFC 6979, HMAC-SHA256, low-S, DER) —
//! o esquema que Libplanet e o `@planetarium/account` usam. Portado do
//! `src/utils/sign.ts` do launcher original (que assina via `@planetarium/account`)
//! com a mesma semântica: assina-se os bytes do encoding Bencodex do dict.

use k256::ecdsa::signature::hazmat::{PrehashSigner, PrehashVerifier};
use k256::ecdsa::{Signature, SigningKey};
use sha2::{Digest, Sha256};

/// Chave privada a partir de bytes de 32 (hex com ou sem 0x).
pub fn private_key_from_hex(hex_str: &str) -> anyhow::Result<SigningKey> {
    let hex_str = hex_str.trim();
    let hex_str = hex_str.strip_prefix("0x").unwrap_or(hex_str);
    let bytes = hex::decode(hex_str).map_err(|e| anyhow::anyhow!("hex inválido: {e}"))?;
    SigningKey::from_slice(&bytes).map_err(|e| anyhow::anyhow!("chave privada inválida: {e}"))
}

/// Assina `message` (bytes): SHA-256 → RFC 6979 determinístico → DER low-S.
pub fn sign(private_key: &SigningKey, message: &[u8]) -> anyhow::Result<Vec<u8>> {
    let prehash = Sha256::digest(message);
    let signature: Signature = private_key
        .sign_prehash(&prehash)
        .map_err(|e| anyhow::anyhow!("falha ao assinar: {e}"))?;
    Ok(signature.to_der().as_bytes().to_vec())
}

/// Verifica `message` contra assinatura DER com a chave pública da chave privada.
pub fn verify(private_key: &SigningKey, message: &[u8], signature_der: &[u8]) -> bool {
    let Ok(signature) = Signature::from_der(signature_der) else {
        return false;
    };
    let prehash = Sha256::digest(message);
    private_key
        .verifying_key()
        .verify_prehash(&prehash, &signature)
        .is_ok()
}

/// Chave pública comprimida (33 bytes) — usada como `sub` no JWT do 9capi.
pub fn compressed_public_key(private_key: &SigningKey) -> [u8; 33] {
    let point = private_key.verifying_key().to_encoded_point(true);
    let mut out = [0u8; 33];
    out.copy_from_slice(point.as_bytes());
    out
}

/// Chave pública NÃO-comprimida (65 bytes) — o transferAsset do launcher usa
/// `publicKey.toHex("uncompressed")` na actionTxQuery (paridade com transfer.ts).
pub fn uncompressed_public_key(private_key: &SigningKey) -> [u8; 65] {
    let point = private_key.verifying_key().to_encoded_point(false);
    let mut out = [0u8; 65];
    out.copy_from_slice(point.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_key() -> SigningKey {
        let seed: Vec<u8> = (1u8..=32).collect();
        SigningKey::from_slice(&seed).unwrap()
    }

    /// Mesmo vetor congelado da família Planetarium (RFC 6979 determinístico).
    #[test]
    fn signature_matches_frozen_planetarium_vector() {
        let key = test_key();
        let message = b"ChroniclesCommander-fake-unsigned-transaction";
        let signature = sign(&key, message).unwrap();
        assert_eq!(
            hex::encode(&signature),
            "30450221008ab8d822af3bacd15c2fc4086128050e45b6323e4bcf41063ea696152f4d969\
             d022057675a3cd67e1c1ab73a36bb287276922100ac3615bd2e27d431b9179498ad6f",
        );
        assert!(verify(&key, message, &signature));
    }

    #[test]
    fn uncompressed_public_key_starts_with_04() {
        let key = test_key();
        let uncompressed = uncompressed_public_key(&key);
        assert_eq!(uncompressed[0], 0x04);
        let compressed = compressed_public_key(&key);
        assert_eq!(compressed[0], 0x02);
    }
}
