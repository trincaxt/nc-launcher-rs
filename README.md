# nc-launcher-rs

[![CI](https://github.com/trincaxt/nc-launcher-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/trincaxt/nc-launcher-rs/actions/workflows/ci.yml)
[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)

**A lightweight community launcher for Nine Chronicles in Rust & Tauri 2** — port of [planetarium/9c-launcher](https://github.com/planetarium/9c-launcher) from TypeScript/Electron to Rust/Tauri.

> **License & Attribution:** This project is a derivative work of
> `planetarium/9c-launcher` (GPL-3.0) and is distributed under **GNU GPL v3.0**
> (see [LICENSE](LICENSE) and [NOTICE](NOTICE)).
> *Nine Chronicles* and *Planetarium* are trademarks and assets of Planetarium Labs.
> `nc-launcher-rs` is an independent community project with no official affiliation with Planetarium Labs.

---

## English Overview

`nc-launcher-rs` provides a native Rust backend (`k256` / RustCrypto) paired with a Tauri 2 desktop shell (WebKitGTK on Linux), keeping full compatibility with Nine Chronicles Web3 v3 keystores and headless GraphQL nodes.

### Features
- **Keystore & Signing (`nc-core`):** Web3 Secret Storage v3 (`create`, `import` from private key or keystore JSON, `unlock`, `list`), `secp256k1` signing, EIP-55 addresses, memory wiping (`zeroize` / `wipe_bytes`), and Key Export via encrypted QR Code (SVG).
- **Wallet & Bridge (`nc-wallet`):** NCG balance, `transferAsset` with confirmation polling, interplanetary bridge routing, WNCG swap + bridge fee estimation, and Mead Pledge (`get_pledge_status` / `approve_pledge`).
- **Player Manager (`nc-game`):** APV manifest check, streaming download with partial tarball resume, native extraction, and single-instance launch/stop.
- **Desktop App (`app/`) & CLI (`cli/`):** Official-aligned UI + switchable Community theme, node selector with automatic failover, system tray, and scriptable CLI.

### Platform Support
- **Linux (x86_64):** supported and tested (`.AppImage`, `.deb`, native CLI).
- **Windows (x86_64):** experimental — CI builds `.msi`, NSIS `-setup.exe`, and CLI `.exe`, but wallet creation/send/game launch were not yet validated on Windows hardware.
- **macOS (universal):** experimental — CI builds the `.dmg` and universal CLI, but the flow was not yet validated on macOS hardware.

### Build & Run

```bash
# Desktop bundles (.AppImage / .deb)
cd app && npx @tauri-apps/cli build
# → target/release/bundle/appimage/nc-launcher-rs_0.1.6_amd64.AppImage
# → target/release/bundle/deb/nc-launcher-rs_0.1.6_amd64.deb

# CLI
cargo build --release -p nc-launcher
./target/release/nc-launcher nodes list
./target/release/nc-launcher nodes use <endpoint>
./target/release/nc-launcher game check
./target/release/nc-launcher game update
./target/release/nc-launcher game launch

# Prefer piped stdin for passwords (avoids shell history & /proc/<pid>/environ)
printf '%s\n' "$PASS" | ./target/release/nc-launcher send 0x… 1.00
```

### Architecture

```
crates/
├── nc-core/     # Web3 v3 keystore, secp256k1 signer, EIP-55 address, Bencodex, GraphQL, node manifest
├── nc-wallet/   # NCG balance, transferAsset, interplanetary bridge, WNCG swap fee, Mead Pledge
├── nc-game/     # Player APV manifest, streaming download/resume, extraction, launch
app/             # Tauri 2 desktop UI (restricted CSP, Key Export QR, theme switcher, tray)
cli/             # nc-launcher CLI
```

### Security & Documentation
- Security policy & vulnerability reporting: [SECURITY.md](SECURITY.md)
- Known limitations (argv fallback for old clients, upstream manifest without hashes, unsigned Windows/macOS bundles): [SECURITY.md#known-limitations](SECURITY.md#known-limitations)
- Contributing & local checks: [CONTRIBUTING.md](CONTRIBUTING.md)
- Release history: [CHANGELOG.md](CHANGELOG.md)

---

## Resumo em Português

**Launcher comunitário para Nine Chronicles em Rust e Tauri 2** — alternativa leve com criptografia auditável (`k256` / RustCrypto), compatível com os keystores Web3 v3 e nós GraphQL do ecossistema Nine Chronicles.

### Status do Roadmap

| Fase | Escopo | Status |
|---|---|---|
| **P0** | Keystore Web3 v3 + wallet NCG (`balance`/`send`) + node selector + CLI | ✅ Concluído |
| **P1** | Game manager (`nc-game`) + app desktop Tauri 2 (Login, Lobby, QR Code, Temas, Tray) | ✅ Concluído |
| **P2** | Mead Pledge (`approvePledge`), bridge fee, roteamento interplanetário e `swap_to_wncg` | ✅ Concluído |
| **P3** | CI/CD (GitHub Actions), `SECURITY.md`, releases Linux/Windows/macOS com SHA-256 | ✅ CI/Releases; Windows/macOS experimentais (sem teste em hardware) |
