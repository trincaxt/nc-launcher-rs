# nc-launcher-rs

**Nine Chronicles community launcher in Rust** — port do [planetarium/9c-launcher](https://github.com/planetarium/9c-launcher) para Rust e Tauri 2.

> **Licença e atribuição:** este projeto é um trabalho derivado de
> `planetarium/9c-launcher` (GPL-3.0) e é distribuído sob **GPL-3.0**
> (veja [LICENSE](LICENSE) e [NOTICE](NOTICE)).
> *Nine Chronicles* e *Planetarium* são marcas e ativos de propriedade da
> Planetarium Labs. Este é um projeto comunitário independente, sem
> afiliação oficial com a Planetarium Labs.

**Objetivo:** oferecer uma alternativa leve em Rust/Tauri 2 (WebKitGTK no Linux),
com menor consumo de memória e fundação criptográfica auditável (`k256` / RustCrypto),
mantendo compatibilidade com o keystore e os nós do ecossistema Nine Chronicles.

## Como compilar e rodar

```bash
# Pacotes desktop (AppImage / .deb)
cd app && npx @tauri-apps/cli build
# → target/release/bundle/appimage/nc-launcher-rs_0.1.0_amd64.AppImage
# → target/release/bundle/deb/nc-launcher-rs_0.1.0_amd64.deb

# CLI
cargo build --release
./target/release/nc-launcher nodes list     # lista nós e status de saúde
./target/release/nc-launcher nodes use <endpoint>
./target/release/nc-launcher game check     # compara versão remota e local
./target/release/nc-launcher game update    # baixa e extrai o player
./target/release/nc-launcher game launch
CC_LAUNCHER_PASSWORD=... ./target/release/nc-launcher send 0x… 1.00
```

## Arquitetura

```
crates/
├── nc-core/     # keystore Web3 v3 (create/import/unlock), signer secp256k1,
│                #   address (keccak/EIP-55, paridade Libplanet 5.x), cliente
│                #   GraphQL, seleção de nós (planets manifest) e stage de TX
├── nc-wallet/   # goldBalance (NCG), transferAsset via actionTxQuery e tx status
├── nc-game/     # gerenciador do player (APV manifest, canais, download/launch)
app/             # interface desktop em Tauri 2
cli/             # nc-launcher CLI (keys, send, tip, launch)
```

O launcher opera de forma **nó-first**, consultando diretamente o endpoint
GraphQL do nó selecionado com failover automático entre nós do mesmo planeta.

## Roadmap

| Fase | Escopo |
|---|---|
| **P0** | Keystore Web3 v3 + wallet NCG (balance/send) + node selector + CLI |
| **P1** | Game manager (APV/canais/download/launch) + desktop app Tauri 2 |
| **P2** | Pledges, bridge fee e fluxo WNCG (contratos Ethereum) |
| **P3** | CI e empacotamento de releases |

## Status

- **P0 ✅** — `nc-core` (Bencodex, signer, keystore create/import/unlock, GraphQL, manifest), `nc-wallet` (`transferAsset` + confirmação) e CLI validados E2E contra nó headless.
- **P1 ✅** — `nc-game` (download com streaming de progresso, reuso de tarball parcial e launch do binário `NineChronicles`) e `app/` Tauri 2 (Login, Lobby, Send NCG interplanetário + Swap WNCG, Key Export via QR Code, Settings com seletor de nós, idioma, tray e update manual, além de CSP restrita e `zeroize` na chave em memória).
- **P2 ✅** — Cálculo de bridge fee (`swap_fee` / `ncg_to_wncg`), transferência interplanetária via bridge agent, `swap_to_wncg` + `swap_estimate` na UI, e Mead Pledge (`get_pledge_status` / `approve_pledge` via `stateQuery.pledge` + `actionTxQuery.approvePledge`).
