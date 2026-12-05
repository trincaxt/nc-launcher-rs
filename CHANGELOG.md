# Changelog

All notable changes to `nc-launcher-rs` will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added
- **Key Export QR Code:** Export encrypted Web3 v3 keystore JSON as a blurred SVG QR code with Show/Hide toggle and one-click address copy.
- **Theme Switcher:** Switch between the `Official (9c-launcher)` UI layout/assets and the `Community (art.jpg)` theme in Settings.
- **Mead Pledge (P2):** `get_pledge_status` and `approve_pledge` GraphQL + wallet signing flow with HUD status indicator.
- **GitHub & Security:** `SECURITY.md`, `CONTRIBUTING.md`, `NOTICE`, GitHub Actions CI & Linux/Windows/macOS release workflows, Dependabot, restricted Tauri 2 CSP, `zeroize` on unlocked keys, and `stdin` password support in CLI.

### Fixed
- `swap_estimate` backend command wired for live WNCG swap fee/output estimation.
- Interplanetary `send_ncg` target planet selection in the UI.
- Game `Stop` -> `Start` button state reset and window dimensions (`1300x768`).
- `export_keystore_qr` address matching normalized without `0x` prefix.

## [0.1.10] - 2026-12-05

### Fixed
- **Launcher icons:** use the game character icon for both the tray and the main window, removing the generic Tauri/N logo.

## [0.1.9] - 2026-12-05

### Fixed
- **Tray icon:** use the Nine Chronicles launcher logo embedded at compile time instead of the generic Tauri icon.

## [0.1.8] - 2026-12-05

### Changed
- **Fail-closed key transfer:** on Linux the launcher waits up to 15s for the client's `/proc/<pid>/mem` to become root-owned (`PR_SET_DUMPABLE=0`) before writing the 32 key bytes to stdin. If the client does not harden, the launcher kills it and aborts the transfer.
- **Client bootstrap:** the patched client hardens and reads stdin at `SubsystemRegistration`, before scene load; `--private-key-stdin` without a pipe exits with status 1 instead of hanging.

## [0.1.7] - 2026-12-05

### Added
- **Private key via stdin:** when the client supports `--private-key-stdin`, the launcher sends 32 raw key bytes through the child's stdin instead of argv, with a capability probe and a UI warning for the legacy argv fallback.
- **Linux process hardening:** `prctl(PR_SET_DUMPABLE, 0)` in the launcher and CLI.

## [0.1.6] - 2026-12-03

### Changed
- Login header: larger centered logo with the "Login" title centered below it; form fields stay left-aligned.

## [0.1.5] - 2026-12-03

### Fixed
- Auth panes use `.active` (login/import/create hidden by default), so "Input your private key" no longer appears on the login screen.

## [0.1.4] - 2026-12-03

### Added
- **Create a new key:** password + one-time private key display, saved to the platform keystore.
- **Import a key:** private key hex or encrypted keystore JSON/QR, with password/KDF validation before writing.

### Fixed
- Login password wrapped in `Zeroizing`; `NcgAmount` doc corrected to 10^-2.

## [0.1.3] - 2026-12-03

### Fixed
- **NCG decimals:** corrected to the on-chain 2 decimals (v0.1.2 used 18); `0.001` is now rejected locally instead of by the node.
- **scrypt CPU cap:** added `n*r*p <= 2^25` in addition to the 512 MiB memory cap.
- **TAR extraction:** switched to `unpack_in` (canonicalized, symlink/traversal safe) with tests for `../` and symlink escape.
- **Unlock threading:** KDF now runs in `spawn_blocking`, off the Tauri UI/async thread.

## [0.1.2] - 2026-12-03

### Fixed
- **Cross-platform entropy:** keystore creation and salts use `getrandom` instead of `/dev/urandom`; wallet creation now works on Windows.
- **Exact NCG amounts:** transfer/swap values are parsed as decimal `u128` atomic units with 18 decimals (corrected to 2 in 0.1.3) and reject NaN, infinity, negatives, exponents, and excess decimal places before signing.
- **Integer swap math:** bridge fee, WNCG estimate, and the 100–100,000 NCG range no longer use `f64`.
- **KDF DoS caps:** imported keystores are rejected above PBKDF2 `c = 1,000,000`, scrypt `n = 2^20`, `r/p = 16`, or 1 GiB of scrypt memory.
- **Extraction policy:** TAR no longer preserves SUID/SGID/sticky bits, the game binary is forced to `0755`, and downloads abort on size mismatch when `Content-Length` is absent.
- **`zip` 2.6.1 → 9.9.0:** fixes RUSTSEC-2026-0367/0368/0369/0429/0545/0548.

### Changed
- README now lists Linux, Windows, and macOS as supported and documents the `--private-key` argv and upstream hash limitations.

## [0.1.0] - 2026-11-29

### Added
- **P0 (`nc-core`, `nc-wallet`, `cli`):** Bencodex codec, secp256k1 signer, EIP-55 address derivation, Web3 Secret Storage v3 keystore (create/import/unlock/list), GraphQL client with planet manifest failover, `transferAsset` and transaction confirmation.
- **P1 (`nc-game`, `app`):** Player manifest check, streaming download with partial tarball resume, native extraction, single-instance game launch/stop, and Tauri 2 desktop UI (Login, Lobby, Send NCG, Swap to WNCG, Settings, system tray).
