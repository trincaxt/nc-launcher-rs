//! E2E contra o nó local do usuário (http://localhost:23061) — roda com
//! `cargo test -- --ignored` quando o nó está de pé. Nada é transmitido:
//! assina com chave efêmera e NÃO chama stageTransaction.

use k256::ecdsa::SigningKey;
use nc_core::bencodex::{decode_hex, BKey, BValue};
use nc_core::graphql::GraphQLClient;
use nc_core::signer;

const LOCAL_NODE: &str = "http://localhost:23061/graphql";
const RECIPIENT: &str = "f063d4e268b3db820f8a7e60c35ce8208816e285"; // agente real

fn throwaway_key() -> SigningKey {
    let mut seed = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut seed))
        .expect("/dev/urandom");
    SigningKey::from_slice(&seed).unwrap()
}

use std::io::Read;

/// O fluxo COMPLETO de transfer.ts sem o stage: unsigned real do nó →
/// inject 'u' → sign → 'S' → verificar assinatura contra o dict re-encodado.
#[tokio::test]
#[ignore = "precisa do nó local em localhost:23061"]
async fn transfer_flow_against_local_node() {
    let key = throwaway_key();
    let sender_addr20 = nc_core::address::derive_address(&key);
    let sender = hex::encode(sender_addr20);
    let gql = GraphQLClient::new(LOCAL_NODE).unwrap();

    // 1. unsigned real do nó (actionTxQuery, publicKey UNCOMPRESSED como o TS)
    let unsigned = gql
        .action_tx_transfer_asset(
            &hex::encode(signer::uncompressed_public_key(&key)),
            &sender,
            RECIPIENT,
            "0.01",
            None,
        )
        .await
        .expect("actionTxQuery.transferAsset contra o nó local");
    println!("unsigned: {} bytes", unsigned.len() / 2);

    // 2. fidelidade do codec: decode → re-encode == bytes originais (tx canônica)
    let raw_bytes = hex::decode(&unsigned).unwrap();
    let dict = decode_hex(&unsigned).unwrap();
    assert_eq!(
        nc_core::bencodex::encode(&dict),
        raw_bytes,
        "codec não reproduziu a transação byte-a-byte"
    );

    // 3. injeta updated addresses (sender + recipient)
    let recipient_bytes: [u8; 20] = hex::decode(RECIPIENT).unwrap()[..20]
        .try_into()
        .unwrap();
    let updated_hex =
        nc_core::tx::add_updated_addresses(&unsigned, &[sender_addr20, recipient_bytes])
            .unwrap();

    // 4. assina (adiciona 'S') e valida a assinatura com a própria chave
    let signed_hex = nc_core::tx::sign_transaction_hex(&updated_hex, &key).unwrap();
    let signed = decode_hex(&signed_hex).unwrap();
    let signature = match signed.get_byte(0x53).expect("chave 'S' ausente") {
        BValue::Bytes(b) => b.clone(),
        _ => panic!("'S' não é bytes"),
    };
    let entries: Vec<(BKey, BValue)> = signed
        .as_dict()
        .unwrap()
        .iter()
        .filter(|(k, _)| *k != BKey::Binary(vec![0x53]))
        .cloned()
        .collect();
    let unsigned_bytes = nc_core::bencodex::encode(&BValue::Dict(entries));
    assert!(
        signer::verify(&key, &unsigned_bytes, &signature),
        "assinatura não valida contra o dict sem 'S'"
    );

    // 5. goldBalance do agente real (leitura)
    let balance = nc_wallet::get_balance(&gql, &format!("0x{RECIPIENT}"))
        .await
        .expect("goldBalance");
    println!("balance do agente real: {balance} NCG (leitura OK)");

    println!(
        "E2E OK — transação {} bytes assinada e verificada; NADA foi transmitido",
        signed_hex.len() / 2
    );
}
