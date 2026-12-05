# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Planned
- MusicBrainz & Discogs metadata client
- ListenBrainz / Last.fm recommendation provider
- Pluggable `AudioProvider` implementations

## [0.1.0] - 2026-12-05

### Added
- Initial Cargo workspace (`riffbox-core`, `riffbox-cli`)
- Core domain types (`Track`, `AudioStream`, `RiffBoxError`) and async traits (`AudioProvider`, `Recommender`)
- GitHub Actions CI workflow (`rustfmt`, `clippy`, `test`, multi-OS release artifacts)
- GitHub Actions Release workflow for `v*` tags
- Minimalist branding assets, bilingual README (`EN` / `RU`), MIT license, and community health files
