# Changelog

All notable changes to `nc-launcher-rs` will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added
- **Key Export QR Code:** Export encrypted Web3 v3 keystore JSON as a blurred SVG QR code with Show/Hide toggle and one-click address copy.
- **Theme Switcher:** Switch between the `Official (9c-launcher)` UI layout/assets and the `Community (art.jpg)` theme in Settings.
- **Mead Pledge (P2):** `get_pledge_status` and `approve_pledge` GraphQL + wallet signing flow with HUD status indicator.
- **GitHub & Security:** `SECURITY.md`, `CONTRIBUTING.md`, `NOTICE`, GitHub Actions CI & Linux release workflows, Dependabot, restricted Tauri 2 CSP, `zeroize` on unlocked keys, and `stdin` password support in CLI.

### Fixed
- `swap_estimate` backend command wired for live WNCG swap fee/output estimation.
- Interplanetary `send_ncg` target planet selection in the UI.
- Game `Stop` -> `Start` button state reset and window dimensions (`1300x768`).
- `export_keystore_qr` address matching normalized without `0x` prefix.

## [0.1.0] - 2026-11-29

### Added
- **P0 (`nc-core`, `nc-wallet`, `cli`):** Bencodex codec, secp256k1 signer, EIP-55 address derivation, Web3 Secret Storage v3 keystore (create/import/unlock/list), GraphQL client with planet manifest failover, `transferAsset` and transaction confirmation.
- **P1 (`nc-game`, `app`):** Player manifest check, streaming download with partial tarball resume, native extraction, single-instance game launch/stop, and Tauri 2 desktop UI (Login, Lobby, Send NCG, Swap to WNCG, Settings, system tray).
