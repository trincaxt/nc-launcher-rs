# Contributing to nc-launcher-rs

Thank you for your interest in contributing to `nc-launcher-rs`!

## Licensing

This project is a derivative work of [planetarium/9c-launcher](https://github.com/planetarium/9c-launcher) and is licensed under **GNU GPL v3.0** (see [LICENSE](LICENSE) and [NOTICE](NOTICE)). By submitting a pull request, you agree that your contributions will be licensed under GPL-3.0.

## Development Setup (Linux)

1. Install Rust (stable) and Node.js.
2. Install Tauri 2 system dependencies for WebKitGTK (see `.github/workflows/ci.yml`).
3. Run checks before opening a PR:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace -- --skip fetch_real_latest_main
```

## Guidelines

- Never commit real keystores, private keys, passwords, or `.env` files.
- Keep cryptographic code in `crates/nc-core` clean, well-tested, and zeroized where secrets are handled.
- Keep commits focused and descriptive.
