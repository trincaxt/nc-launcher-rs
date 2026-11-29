# nc-launcher-rs

**Nine Chronicles launcher em Rust** — port do [planetarium/9c-launcher](https://github.com/planetarium/9c-launcher) (TypeScript/Electron) para Rust/Tauri.

> **Licença e atribuição:** este projeto é um trabalho derivado de
> `planetarium/9c-launcher` (GPL-3.0) e é distribuído sob **GPL-3.0**
> (veja [LICENSE](LICENSE) e [NOTICE](NOTICE)),
> mesmo espírito do original: portar, melhorar e devolver ao ecossistema.
> Nine Chronicles e Planetarium são marcas da Planetarium; este projeto é
> um launcher alternativo da comunidade, sem afiliação oficial (por ora —
> a proposta é mostrar ao Planetarium como opção futura).

**Pitch:** mesmo launcher, sem Chromium embutido. Electron → Tauri 2/WebKitGTK:
binário menor, memória menor, fundação em Rust (k256/RustCrypto) auditável.

## Rodar

```bash
# pacotes
cd app && npx @tauri-apps/cli build
# → target/release/bundle/appimage/nc-launcher-rs_0.1.0_amd64.AppImage
# → target/release/bundle/deb/nc-launcher-rs_0.1.0_amd64.deb

# CLI
cargo build --release
./target/release/nc-launcher nodes list     # seletor + health de todos
./target/release/nc-launcher nodes use <endpoint>
./target/release/nc-launcher game check     # versão remota vs local
./target/release/nc-launcher game update    # baixa + extrai (com progress + reuso de tarball)
./target/release/nc-launcher game launch
CC_LAUNCHER_PASSWORD=... ./target/release/nc-launcher send 0x… 1.00
```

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

**P0 ✅** (2b895f7) — nc-core (bencodex completo, signer, keystore create/import/unlock, graphql, manifest) · nc-wallet (transferAsset + confirm) · CLI · **E2E validado contra nó local** (unsigned real 458 bytes → assinada 580 bytes verificada; adaptations de schema v200510 documentadas).

**P1 ✅** (este) — **nc-game**: protocolo do player decifrado do TS (`latest.json` → tarball → extração nativa tar.gz → launch), download com progress streaming, reuso de tarball parcial (o TODO "continuous download" do TS), correção do bug de manifest deles (size idêntico para 3 plataformas), launch do binário `NineChronicles`. **Validado ao vivo: v51000000001 baixado (605MB), extraído e "em dia"**. **app/ Tauri 2**: UI alinhada ao `9c-launcher` oficial (Login, Lobby full-screen, Send NCG interplanetário + Swap WNCG, Key Export QR Code borrado com toggle, Settings completo com seletor de nós, idioma, tray e update manual, além de CSP restrita e `zeroize` na chave desbloqueada) — AppImage + deb gerados e smoke-tested.

**Descobertas de schema/protocolo**: URL do player = `{base}/{netenv}/player/{path}` (sem o netenv → 403 do CDN); o `latest.json` deles declara o MESMO size para as 3 plataformas (bug de manifest) — o port confia no content_length do CDN; `publicKey` migrou para o actionTxQuery pai no headless v200510; `currency: NCG` obrigatório, máx 2 decimais; node selector com failover (selecionado → mesmo planeta → resto) e stale por planeta.

**P2** (próximo): pledges, bridge fee, swap WNCG (contratos Ethereum).
