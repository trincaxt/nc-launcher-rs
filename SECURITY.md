# Security Policy

## Scope

`nc-launcher-rs` handles cryptographic keystores (Web3 Secret Storage v3), transaction signing (`secp256k1`), and local player management for Nine Chronicles. Security of user keys and funds is our highest priority.

## Design Safeguards

- **Keystore & Signing (`nc-core`):** Pure-Rust cryptography (`k256`, `aes`, `ctr`, `pbkdf2`, `scrypt`, `sha3`) with memory wiping (`zeroize` / `wipe_bytes`) for unlocked key material.
- **No Plaintext Key Export:** Key Export QR Code encodes only the encrypted Web3 Secret Storage v3 JSON from disk; decrypted private keys are never written to disk, logged, or sent over IPC.
- **Game launch key transport (0.1.7+):** when the installed client supports `--private-key-stdin`, the launcher writes 32 raw key bytes to the child's stdin and keeps its own copy in `Zeroizing<[u8; 32]>`. The key does not enter the child's `argv`. The patched client calls `prctl(PR_SET_DUMPABLE, 0)` and reads stdin at `SubsystemRegistration` (before scene load). On Linux the launcher waits up to 15s for `/proc/<pid>/mem` to become root-owned before writing the key; if the client does not harden, the launcher kills it and aborts the transfer (fail-closed). macOS uses `ptrace(PT_DENY_ATTACH)`. Windows has no equivalent in this build. This depends on the client build; the stock client falls back to `--private-key=<hex>` (see Known Limitations).
- **Tauri 2 CSP:** Content Security Policy restricts script/resource loading to `'self'` and local bundled assets.
- **CLI Password Handling:** Passwords are never accepted as command-line arguments; prefer piped `stdin` (`printf '%s\n' ... | nc-launcher ...`) over environment variables.

## Known Limitations

- **Game launch key transport:** when the installed client advertises
  `--private-key-stdin` (the launcher probes the client assembly/metadata), the
  launcher writes exactly 32 raw key bytes to the child's stdin and the key
  never appears in argv. The stock client does not support this flag yet; for
  it the launcher falls back to `--private-key=<hex>` and the UI shows a
  warning. In fallback mode the key is visible in the child's argv to processes
  allowed to inspect it (`/proc/<pid>/cmdline` on Linux). `zeroize` wipes the
  launcher's own copy. Run the launcher on a single-user machine and do not run
  untrusted local software as the same user.
- **Linux process hardening:** the launcher calls `prctl(PR_SET_DUMPABLE, 0)`
  at startup, and the patched client does the same. This blocks
  `/proc/<pid>/{maps,mem,environ}` from other processes with the same UID, at
  the cost of core dumps and debugger attach without root. On macOS the patched
  client calls `ptrace(PT_DENY_ATTACH)`, which may interfere with the crash
  reporter. **Windows is not hardened:** a same-UID process can still open the
  game/launcher with `PROCESS_VM_READ`; a DACL deny or protected process needs
  code signing and hardware validation, so it is not shipped here.
- **No upstream package hash:** the official `latest.json` publishes only
  `path` and `size` (and repeats the same `size` for all three platforms), with
  no SHA-256. Integrity is therefore limited to HTTPS, exact `Content-Length`,
  and traversal-safe extraction. A reused partial archive is validated by size
  only. If Planetarium starts publishing a hash, verify it before extraction.
- **Unsigned Windows/macOS builds:** the MSI/DMG are not code-signed, so
  SmartScreen/Gatekeeper will warn on first run. Verify downloads against the
  release `SHA256SUMS.txt`.
- **KDF cost caps:** imported keystores are rejected above PBKDF2
  `c = 1,000,000`, scrypt `n = 2^20`, `r/p = 16`, 512 MiB of scrypt memory,
  or `n*r*p > 2^25` work. This prevents a malicious keystore from freezing the
  launcher; unlock runs in `spawn_blocking` so the UI stays responsive.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities (especially anything affecting key decryption, transaction signing, path traversal, or Tauri IPC).

Instead, report privately via **GitHub Security Advisories** ("Security" tab -> "Report a vulnerability" on the repository).

Include:
1. Affected crate/file and version or commit hash.
2. Steps to reproduce or proof of concept.
3. Potential impact.

We will acknowledge receipt and work on a fix and advisory promptly.
