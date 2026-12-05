# Contributing to RiffBox

Thank you for your interest in contributing to **RiffBox**!

## Development Workflow

1. Fork the repository and create a new branch from `main`.
2. Ensure you have the latest stable [Rust toolchain](https://rustup.rs/) installed.
3. Run formatting, linting, and tests before pushing:
   ```bash
   cargo fmt --all
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
4. Keep commits focused and descriptive (e.g. `feat(core): ...`, `fix(cli): ...`, `docs: ...`).
5. Update `CHANGELOG.md` under `[Unreleased]` for user-facing changes.

## Project Guidelines

- **Modularity:** Keep `riffbox-core` decoupled from UI frameworks and specific external binaries.
- **No copyrighted content or tracker URLs:** Never commit hardcoded links to piracy sites, copyrighted media, or private API keys.
