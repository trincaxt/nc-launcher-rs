# Security Policy

## Scope

`nc-launcher-rs` handles cryptographic keystores (Web3 Secret Storage v3), transaction signing (`secp256k1`), and local player management for Nine Chronicles. Security of user keys and funds is our highest priority.

## Design Safeguards

- **Keystore & Signing (`nc-core`):** Pure-Rust cryptography (`k256`, `aes`, `ctr`, `pbkdf2`, `scrypt`, `sha3`) with memory wiping (`zeroize` / `wipe_bytes`) for unlocked key material.
- **No Plaintext Key Export:** Key Export QR Code encodes only the encrypted Web3 Secret Storage v3 JSON from disk; decrypted private keys are never written to disk, logged, or sent over IPC.
- **Tauri 2 CSP:** Content Security Policy restricts script/resource loading to `'self'` and local bundled assets.
- **CLI Password Handling:** Passwords are never accepted as command-line arguments; prefer piped `stdin` (`printf '%s\n' ... | nc-launcher ...`) over environment variables.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities (especially anything affecting key decryption, transaction signing, path traversal, or Tauri IPC).

Instead, report privately via **GitHub Security Advisories** ("Security" tab -> "Report a vulnerability" on the repository).

Include:
1. Affected crate/file and version or commit hash.
2. Steps to reproduce or proof of concept.
3. Potential impact.

We will acknowledge receipt and work on a fix and advisory promptly.
