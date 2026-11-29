# nc-launcher-rs

**Nine Chronicles launcher em Rust** — port do [planetarium/9c-launcher](https://github.com/planetarium/9c-launcher) (TypeScript/Electron) para Rust/Tauri.

> **Licença e atribuição:** este projeto é um trabalho derivado de
> `planetarium/9c-launcher` (GPL-3.0) e é distribuído sob **GPL-3.0**,
> mesmo espírito do original: portar, melhorar e devolver ao ecossistema.
> Nine Chronicles e Planetarium são marcas da Planetarium; este projeto é
> um launcher alternativo da comunidade, sem afiliação oficial (por ora —
> a proposta é mostrar ao Planetarium como opção futura).

**Pitch:** mesmo launcher, sem Chromium embutido. Electron → Tauri 2/WebKitGTK:
binário menor, memória menor, fundação em Rust (k256/RustCrypto) auditável.

## Arquitetura

```
crates/
├── nc-core/     # keystore Web3 v3 (create/import/unlock), signer secp256k1,
│                #   address (keccak/EIP-55, paridade Libplanet 5.x), cliente
│                #   GraphQL, seleção de nós (planets manifest), stage de TX
├── nc-wallet/   # goldBalance (NCG), transferAsset via actionTxQuery do nó, tx status
├── nc-game/     # (P1) APV manifest, canais main/preview/internal, download/launch
app/            # (P1) shell Tauri 2 — UI enxuta, o anti-Electron
cli/            # nc-launcher CLI: keys, send, tip, launch
```

**Princípio nó-first** (aprendido no port do bot): tudo que o headless GraphQL
do próprio nó serve não depende de nenhum backend de terceiros.

## Roadmap

| Fase | Escopo |
|---|---|
| **P0** | keystore completo + wallet NCG (balance/send) + node select + CLI |
| **P1** | game manager (APV/canais/download/launch) + shell Tauri |
| **P2** | pledges, bridge fee, swap WNCG (contratos Ethereum) |
| **P3** | CI, releases, oferta ao Planetarium |

## Status

P0 em construção.
