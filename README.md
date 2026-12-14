<p align="center">
  <img src="assets/logo-banner.jpg" alt="RiffBox" width="560" />
</p>

<p align="center">
  <strong>Modular, open-source music streamer &amp; recommendation engine built in Rust.</strong>
</p>

<p align="center">
  <a href="README.md">English</a> • <a href="README.ru.md">Русский</a> • <a href="CHANGELOG.md">Changelog</a> • <a href="LICENSE">MIT License</a>
</p>

<p align="center">
  <a href="https://github.com/pirotehnikng-cloud/RiffBox/actions/workflows/ci.yml">
    <img src="https://github.com/pirotehnikng-cloud/RiffBox/actions/workflows/ci.yml/badge.svg" alt="CI" />
  </a>
  <a href="https://github.com/pirotehnikng-cloud/RiffBox/releases/latest">
    <img src="https://img.shields.io/github/v/release/pirotehnikng-cloud/RiffBox?color=d95d24&label=Release" alt="Latest Release" />
  </a>
  <a href="https://github.com/pirotehnikng-cloud/RiffBox/releases">
    <img src="https://img.shields.io/github/downloads/pirotehnikng-cloud/RiffBox/total?color=00c882&label=Downloads" alt="Total Downloads" />
  </a>
</p>

---

## Overview

**RiffBox** is an open-source music player and streaming architecture written in **Rust**. It separates **metadata & recommendations** from **audio delivery**, allowing you to combine open music catalogs (**MusicBrainz**, **Discogs**), discovery engines (**ListenBrainz**, **Last.fm**, local preference ranking), and pluggable audio backends (local files, P2P/BitTorrent, YouTube, SoundCloud, etc.) behind a single unified interface.

> [!NOTE]
> RiffBox is currently in early active development (`v0.1.0` core workspace & CI foundation).

## Architecture (Cargo Workspace)

- `crates/riffbox-core` — Core domain models (`Track`, `AudioStream`, `RiffBoxError`) and replaceable async traits (`AudioProvider`, `Recommender`).
- `crates/riffbox-cli` — Minimal CLI runner for validating builds, tests, and core workflows.
- `.github/workflows/ci.yml` — Automated formatting (`rustfmt`), linting (`clippy`), unit tests, and cross-platform builds (Linux, Windows, macOS).
- `.github/workflows/release.yml` — Automated GitHub Releases on `v*` tags.

## Roadmap

- [x] Modular Cargo Workspace & trait-based core (`riffbox-core`)
- [x] Cross-platform CI & Release automation
- [ ] MusicBrainz & Discogs metadata resolver
- [ ] ListenBrainz / Last.fm recommendation provider + local taste ranker
- [ ] Pluggable `AudioProvider` backends (local library, `librqbit` streaming, `yt-dlp` / open streams)
- [ ] Audio playback engine (`symphonia` + `rodio` / `cpal`)
- [ ] Desktop UI (Tauri) & self-hosted Web UI

## Getting Started

Prerequisites: [Rust toolchain](https://rustup.rs/) (stable).

```bash
git clone https://github.com/pirotehnikng-cloud/RiffBox.git
cd RiffBox
cargo test --workspace
cargo run -p riffbox-cli
```

## Contributing

Contributions, bug reports, and feature ideas are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) and our [Code of Conduct](CODE_OF_CONDUCT.md) before opening a pull request.

## Legal & Copyright Disclaimer

RiffBox is a **general-purpose, neutral software tool** distributed under the [MIT License](LICENSE).

- RiffBox **does not host, store, distribute, or index** any copyrighted audio files, torrents, or media streams.
- The repository contains **no hardcoded links** to third-party trackers or unauthorized media sources.
- All third-party integrations are optional, user-configured plugins/providers.
- Users are **solely responsible** for ensuring that their use of RiffBox, any configured providers, and any accessed content complies with applicable local copyright laws and third-party Terms of Service.
- The authors and contributors provide the software **"AS IS"**, without warranty of any kind, and assume no liability for how the software is used by third parties.
