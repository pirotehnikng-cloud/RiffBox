<p align="center">
  <img src="assets/logo-banner.jpg" alt="RiffBox" width="560" />
</p>

<p align="center">
  <strong>Модульный open-source музыкальный стример и рекомендательный плеер на Rust.</strong>
</p>

<p align="center">
  <a href="README.md">English</a> • <a href="README.ru.md">Русский</a> • <a href="CHANGELOG.md">История изменений</a> • <a href="LICENSE">Лицензия MIT</a>
</p>

<p align="center">
  <a href="https://github.com/pirotehnikng-cloud/RiffBox/actions/workflows/ci.yml">
    <img src="https://github.com/pirotehnikng-cloud/RiffBox/actions/workflows/ci.yml/badge.svg" alt="CI" />
  </a>
  <a href="https://github.com/pirotehnikng-cloud/RiffBox/releases/latest">
    <img src="https://img.shields.io/github/v/release/pirotehnikng-cloud/RiffBox?color=d95d24&label=Release" alt="Latest Release" />
  </a>
  <a href="https://github.com/pirotehnikng-cloud/RiffBox/releases">
    <img src="https://img.shields.io/github/downloads/pirotehnikng-cloud/RiffBox/total?color=00c882&label=Downloads" alt="Скачивания" />
  </a>
</p>

---

## О проекте

**RiffBox** — это музыкальный плеер с открытым исходным кодом на **Rust**. Проект разделяет **каталог метаданных и рекомендации** от **источников аудио**, позволяя объединить открытые музыкальные базы (**MusicBrainz**, **Discogs**), рекомендательные движки (**ListenBrainz**, **Last.fm**, локальное ранжирование вкусов) и сменные провайдеры звука (локальные файлы, P2P/BitTorrent, YouTube, SoundCloud и др.) за единым интерфейсом.

> [!NOTE]
> Проект находится на ранней стадии активной разработки (базовый Cargo Workspace `v0.1.0` и настроенный CI/CD).

## Архитектура (Cargo Workspace)

- `crates/riffbox-core` — ядро: каноническая модель трека (`Track`, `AudioStream`, `RiffBoxError`) и заменяемые асинхронные трейты (`AudioProvider`, `Recommender`).
- `crates/riffbox-cli` — стартовый CLI-раннер для проверки сборки и тестов ядра.
- `.github/workflows/ci.yml` — автоматическая проверка (`rustfmt`, `clippy`), тесты и сборка под Linux, Windows и macOS.
- `.github/workflows/release.yml` — автоматическая публикация релизов при пуше тега `v*`.

## Дорожная карта

- [x] Модульный Cargo Workspace и базовая архитектура на трейтах (`riffbox-core`)
- [x] Кроссплатформенный CI и автосборка релизов на GitHub Actions
- [ ] Интеграция метаданных MusicBrainz и Discogs
- [ ] Движок рекомендаций (ListenBrainz / Last.fm + локальный профиль вкусов)
- [ ] Подключаемые провайдеры аудио (`AudioProvider`: локальная библиотека, стриминг через `librqbit`, `yt-dlp` / открытые потоки)
- [ ] Нативный аудио-движок (`symphonia` + `rodio` / `cpal`)
- [ ] Десктопный интерфейс (Tauri) и self-hosted Web UI

## Быстрый старт

Требования: установленный [Rust toolchain](https://rustup.rs/) (stable).

```bash
git clone https://github.com/pirotehnikng-cloud/RiffBox.git
cd RiffBox
cargo test --workspace
cargo run -p riffbox-cli
```

## Участие в разработке

Будем рады идеям, баг-репортам и Pull Request! Перед отправкой изменений ознакомьтесь с [CONTRIBUTING.md](CONTRIBUTING.md) и [Code of Conduct](CODE_OF_CONDUCT.md).

## Правовая информация и отказ от ответственности

RiffBox является **нейтральным программным инструментом общего назначения** и распространяется по лицензии [MIT](LICENSE).

- RiffBox **не хранит, не размещает, не распространяет и не индексирует** защищённые авторским правом аудиофайлы, торренты или медиапотоки.
- В репозитории **отсутствуют встроенные ссылки** на сторонние трекеры или неавторизованные источники контента.
- Все интеграции со сторонними источниками являются опциональными модулями, которые пользователь настраивает самостоятельно.
- Пользователь **несёт полную единоличную ответственность** за соблюдение применимого законодательства об авторском праве и условий использования сторонних сервисов.
- Авторы и контрибьюторы предоставляют ПО **«КАК ЕСТЬ» («AS IS»)**, без каких-либо гарантий, и не несут ответственности за способы его использования третьими лицами.
