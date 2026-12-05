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
- **Game launch key transport:** `--private-key-stdin` (32 raw bytes over stdin) when the installed client supports it; legacy `--private-key=<hex>` argv fallback with a UI warning otherwise.
- **Desktop App (`app/`) & CLI (`cli/`):** Official-aligned UI + switchable Community theme, node selector with automatic failover, system tray, and scriptable CLI.

### Platform Support
- **Linux (x86_64):** supported and tested (`.AppImage`, `.deb`, native CLI).
- **Windows (x86_64):** experimental — CI builds `.msi`, NSIS `-setup.exe`, and CLI `.exe`, but wallet creation/send/game launch were not yet validated on Windows hardware.
- **macOS (universal):** experimental — CI builds the `.dmg` and universal CLI, but the flow was not yet validated on macOS hardware.

### Build & Run

```bash
# Desktop bundles (.AppImage / .deb)
cd app && npx @tauri-apps/cli build
# → target/release/bundle/appimage/nc-launcher-rs_0.1.10_amd64.AppImage
# → target/release/bundle/deb/nc-launcher-rs_0.1.10_amd64.deb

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

### Private Key Transport (0.1.7+)

The launcher avoids putting the game's private key on the child process command line when the installed client supports `--private-key-stdin`:

| Installed client | Transport | Key in `argv`? |
|---|---|---|
| Custom build with `--private-key-stdin` | 32 raw bytes written to the child's stdin; pipe closed after the write | No |
| Stock/official client | `--private-key=<hex>` fallback | Yes |

The launcher probes the installed client (`Nekoyume.dll` for Mono, `global-metadata.dat` for IL2CPP) for the flag. If present, the key is written via stdin and kept in `Zeroizing<[u8; 32]>`; if not, the UI shows a warning and the legacy argv path is used. The patched client hardens the process and reads stdin at `RuntimeInitializeOnLoadMethod(SubsystemRegistration)`, before scene load. On Linux the launcher then waits up to 15s for `/proc/<pid>/mem` to become root-owned; if the client does not enter the non-dumpable state, the launcher kills it and aborts the key transfer (fail-closed).

This is **defense in depth, not a guarantee**: it removes the key from `argv`/`/proc/<pid>/cmdline` and, on Linux, `prctl(PR_SET_DUMPABLE, 0)` blocks `/proc/<pid>/{maps,mem,environ}` from other processes of the same UID. macOS uses `ptrace(PT_DENY_ATTACH)` against debugger attach, but not a protected process; Windows has no equivalent here, so a same-UID process can still open the game/launcher with `PROCESS_VM_READ`. Local root, malware running as the same user, or a client build that logs the key can still recover it. The full benefit requires the patched client; the stock client still uses argv.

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

### Transporte da private key (0.1.7+)

Com um cliente que aceita `--private-key-stdin`, o launcher escreve 32 bytes crus no stdin do jogo e a chave **não aparece no `argv`**. O launcher detecta o suporte no cliente instalado (`Nekoyume.dll` no Mono, `global-metadata.dat` no IL2CPP). O cliente oficial ainda não tem o flag; nesse caso o launcher cai no `--private-key=<hex>` e avisa na UI. O cliente patchado chama `prctl(PR_SET_DUMPABLE, 0)` e lê o stdin no `RuntimeInitializeOnLoadMethod(SubsystemRegistration)`, antes do scene load. No Linux o launcher espera até 15s para `/proc/<pid>/mem` virar root; se o cliente não entrar no estado non-dumpable, o launcher mata o processo e aborta a transferência da chave (fail-closed).

É uma camada extra, não uma garantia: no Linux o `prctl(PR_SET_DUMPABLE, 0)` também bloqueia `/proc/<pid>/{maps,mem,environ}` para outros processos do mesmo UID. No macOS usamos `ptrace(PT_DENY_ATTACH)` contra debugger, mas não é um protected process; no Windows não há equivalente nesta build, então um processo do mesmo usuário ainda pode abrir o jogo/launcher com `PROCESS_VM_READ`. Root, malware rodando como o mesmo usuário ou um cliente que logue a chave ainda conseguem obtê-la. O ganho completo depende do cliente patchado; o cliente oficial continua usando argv.
