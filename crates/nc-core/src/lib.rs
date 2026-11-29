//! nc-core — núcleo do nc-launcher-rs.
//!
//! Port de `planetarium/9c-launcher` (TypeScript, GPL-3.0) para Rust:
//! - `bencodex.rs`   ← `@planetarium/bencodex` (codec completo, ordem canônica)
//! - `signer.rs`     ← `@planetarium/account` (RFC 6979, low-S, DER)
//! - `address.rs`    ← `src/utils/eip55.ts` (EIP-55 + variante EIP-1191 de chainId)
//! - `tx.rs`         ← `src/utils/sign.ts` (signTransactionHex, updated addresses)
//! - `keystore.rs`   ← `src/renderer/hooks/useKeyImport.ts` + account-web3-secret-storage
//! - `graphql.rs`    ← `src/utils/graphql.ts` / `useTip` / `useBalance` / `useTx`
//! - `manifest.rs`   ← `src/utils/nodeSelector.ts` / `planetAccess.ts`
//!
//! Licença: GPL-3.0 (mesma do original). Copyright do original: Planetarium.

pub mod address;
pub mod bencodex;
pub mod config;
pub mod graphql;
pub mod keystore;
pub mod manifest;
pub mod nodes;
pub mod signer;
pub mod tx;
