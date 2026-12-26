# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Planned
- Telegram MTProto source

## [0.12.0] - 2026-12-27

### Added
- Album cover art fetching (Deezer) rendered in the LCD deck
- Karaoke synchronized LRC lyrics highlighting & auto-scroll (`lrclib.net`)
- Real-time 16-band Goertzel audio spectrum visualizer with `MODE: WAVE ⇄` / `SPEC ⇄` switcher
- RMS ReplayGain loudness normalization (`normalize_volume`) and smooth Crossfade (`0–5s`)
- Windows global hardware media keys (`Play/Pause`, `Next`, `Prev`) via `RegisterHotKey`
- Podcast RSS feed playback (`podcast:<rss_url>`)

### Fixed
- Encode RuTracker login & search queries in `Windows-1251`
- Do not fail public torrent search with `Nyaa` network errors when other indexers succeeded with empty results

## [0.11.5] - 2026-12-13

### Fixed
- Reuse the shared DHT-enabled `librqbit` session (`persistence: None`) and dynamically switch selected files via `session.update_only_files` on `AlreadyManaged`, keeping DHT peers warm and matching each track by filename inside the shared per-torrent folder
- Increase torrent download wait timeout to 90s

## [0.11.4] - 2026-12-13

### Fixed
- Set `disable_dht_persistence: true` via `Session::new_with_opts` in `librqbit` sessions to eliminate `error initializing persistent DHT`
- Move `LYR`, `FAV`, `HIST`, `LIVE`, and `💾` buttons onto a second toolbar row so they never overlap with the `VOL` slider

## [0.11.3] - 2026-12-13

### Fixed
- Use an isolated `librqbit` session per track download and return cached tracks immediately, eliminating `AlreadyManaged` / `downloaded torrent audio file not found` errors when playing a second track from the same torrent

## [0.11.2] - 2026-12-13

### Fixed
- Route `torrent:` and `radio:` tracks directly inside `resolve_track_smart` so they are never intercepted by other providers
- Use `itorrents.org` `.torrent` cache + 30s add timeout / 60s download timeout in `TorrentProvider::resolve_with_quality`
- Skip background `schedule_prefetch` for `torrent:` and `radio:` tracks to prevent `librqbit` `AlreadyManaged` collisions and bandwidth contention

## [0.11.1] - 2026-12-12

### Added
- Optional authenticated **RuTracker** search (`RUTRACKER` login/password fields in Settings, Windows-1251 decoding via `encoding_rs`, merged into torrent search results)

### Fixed
- Dynamically apply selected color palette (`DARK`, `LCD`, `AMBER`, `LIGHT`) across panels, widgets, text, and accents via `apply_theme`

## [0.11.0] - 2026-12-12

### Added
- Radio Browser live stations (`LIVE` button and `radio:<query>` search)
- Synced/plain lyrics viewer (`LYR` button powered by `lrclib.net`)
- Favorites (`FAV` / `★`), listening History (`HIST`), and `.m3u`/`.m3u8` playlist import/export (`M3U IN` / `M3U OUT`)
- Fast `.torrent` cache lookup (`itorrents.org`) with 30s `librqbit` metadata fallback timeout
- Custom 10-band EQ presets (`SAVE EQ` / delete), `ReplayGain` normalization setting, and theme selector (`DARK`, `LCD`, `AMBER`, `LIGHT`)
- Save current audio track button (`💾`), GitHub Releases update checker (`CHECK UPDATES`), and persistent window size

## [0.10.1] - 2026-12-07

### Changed
- Embed Settings as an inline right-side drawer (`egui::SidePanel::right`) instead of a separate OS window, automatically expanding window width when opened
- Upgrade Equalizer from 5 bands to 10 bands (`31Hz`–`16kHz`) with 6 presets (`FLAT`, `ROCK`, `BASS`, `VOCAL`, `JAZZ`, `CLUB`) and backwards-compatible settings loading

## [0.10.0] - 2026-12-07

### Added
- Unified `rodio` audio engine across all platforms (fixes Windows torrent playback) with real-time 5-band biquad Equalizer (`EQ` panel + presets: `FLAT`, `ROCK`, `BASS`, `VOCAL`, `JAZZ`)
- Real audio waveform visualizer under the timer (`draw_waveform`) computed from decoded audio samples with click-to-seek and automatic duration detection
- Multi-source concurrent torrent aggregator (`Knaben`, `Bitsearch`, `APIBay`, `Nyaa`) with interactive torrent release picker in the playlist area
- Folder picker buttons (`📂`) next to `MUSIC DIR` and `TORRENT DIR` in Settings
- Windows Taskbar Thumbnail Toolbar (`ITaskbarList3`) with `Prev`, `Play/Pause`, and `Next` buttons on hover
- Larger main window (`680x740`) and Russian hover tooltips across controls

## [0.9.10] - 2026-12-06

### Fixed
- Query top 4 torrent magnet candidates concurrently via `JoinSet` so dead peers on #1 do not time out the entire search
- Reject zero-filled/sparse downloaded torrent files before passing them to the audio player

## [0.9.9] - 2026-12-06

### Fixed
- Isolate torrent downloads per `(torrent_hash, file_idx)` directory and reject empty/stub files (< 1 KiB) so `librqbit` never serves stale or 0-byte audio buffers
- Filter out video releases (`.mkv`, `WEB-DLRip`, `1080p`, etc.) and prioritize music releases (`FLAC`/`MP3`/`320` and matching artist titles) in Bitsearch results
- Parse real artist, album, and track title from torrent file paths instead of labeling every track `Torrent`
- Add 45s timeout to torrent file downloads

## [0.9.8] - 2026-12-06

### Fixed
- Prevent `SEARCHING` / `BUSY` from hanging indefinitely when `librqbit` cannot fetch magnet metadata from peers (added 10s session init timeout, 12s metadata timeout, and 20s overall torrent search deadline)
- Add HTTP/HTTPS public trackers to synthesized magnet links for networks where UDP trackers are blocked

## [0.9.7] - 2026-12-06

### Added
- Bitsearch (`bitsearch.to/api/v1/search`) public audio index for Cyrillic/Russian and FLAC/MP3 torrent search

### Fixed
- Surface actual torrent search errors instead of `No metadata source enabled in Settings` when `prefer_torrent` is active and other sources are disabled

## [0.9.6] - 2026-12-06

### Added
- Built-in public audio torrent search (`TorrentProvider::search_public` using Knaben and APIBay JSON APIs) requiring no local Prowlarr/Jackett/Bitmagnet installation or manual links
- `prefer_torrent` setting ("Искать торренты первыми") and automatic fallback to public torrent search when other metadata sources fail or are disabled

## [0.9.5] - 2026-12-06

### Added
- Persistent torrent library (`torrents.json`), `TOR` quick-view button, and search integration across saved torrents
- Drag & drop `.torrent` files directly into the RiffBox window
- Optional `TORZNAB URL` / `TORZNAB KEY` (`torrent:<query>`) and `TORRENT DIR` settings for automated Prowlarr/Jackett/Bitmagnet search
- Automatic audio cache cleanup on exit (`clear_cache_on_exit` in Settings) and 25-track rolling cache limit (`trim_audio_cache`)

## [0.9.4] - 2026-12-06

### Added
- Non-repeating track history (`played_indices`) within the active playlist for both sequential and `SHUF` modes
- Automatic continuous Radio generation and playback when all tracks in the current playlist have been played

## [0.9.3] - 2026-12-06

### Fixed
- Merge recommendations across Last.fm, ListenBrainz, Deezer Radio, and Deezer search up to 15 unique tracks so `RADIO` never returns empty or sparse lists
- Strip `feat.` suffixes from seed artist names before querying recommendation engines

## [0.9.2] - 2026-12-06

### Added
- `SHUF` (Shuffle) toggle button in the player deck to play playlists in random order (persisted in `settings.json`)
- `LastFmRecommender` (`ws.audioscrobbler.com`) for accurate Russian & international artist/track recommendations (with optional `LAST.FM KEY` in Settings)
- `PromoDjProvider` (`promodj.com`) for Russian electronic & DJ tracks (`promodj:<query>`)

## [0.9.1] - 2026-12-06

### Fixed
- High-contrast bright text (`Color32::from_gray(235)`) and dark visuals in the separate **Settings** OS window so all labels are crisp and readable

## [0.9.0] - 2026-12-06

### Added
- `AudiusProvider` (`api.audius.co`) for free 320 kbps MP3 streaming and catalog search (`audius:<query>`)
- `BandcampProvider` (`bandcamp.com`) for indie/rock catalog search (`bandcamp:<query>`) and playback via `yt-dlp`
- `LocalLibraryProvider` (`lofty`) to scan a configurable `MUSIC DIR` for local FLAC/MP3/M4A/OGG/WAV files

## [0.8.0] - 2026-12-06

### Added
- Separate, resizable native OS window for **Settings** (`show_viewport_immediate`) that can be moved outside the player window
- `ArchiveProvider` (`archive.org`) for open-catalog audio search and FLAC/MP3/OGG playback
- `SoundCloud` (`scsearch3` via `yt-dlp`) audio provider and separate source toggles in Settings

## [0.7.0] - 2026-12-06

### Added
- `SETTINGS` button and modal window with **Audio/Metadata Sources** toggles (`MusicBrainz`, `Deezer`, `yt-dlp`, `BitTorrent`), **Proxy** configuration, **Cache management**, and **About** section
- Persistent settings (`riffbox_settings.json`) saving volume, bitrate preset, proxy, and enabled sources across restarts

## [0.6.0] - 2026-12-06

### Added
- Interactive clickable & draggable seek bar in `riffbox-gui` (`MediaPlaybackSession::SetPosition` on Windows, `Sink::try_seek` on Linux/macOS)
- Multi-track background prefetch cache (`prefetch_cache`) that preloads the first 3 tracks after `SEARCH`/`RADIO` and up to 3 upcoming tracks ahead for instant switching
- Faster `ytsearch3` lookup in `YtDlpProvider`

## [0.5.2] - 2026-12-06

### Fixed
- Extract raw ADTS `.aac` frames from YouTube DASH fragmented MP4 (`ftypdash`) containers in pure Rust (`dash_m4a_to_adts`) so playback starts at `00:00` instead of jumping to the end of the file

## [0.5.1] - 2026-12-06

### Fixed
- Use unique rotating filenames (`playback_<n>.<ext>`) in `WinAudioPlayer` to prevent Windows file-lock errors (`os error 32`) when switching tracks
- Track `has_started` in `WinAudioPlayer::is_finished()` so tracks never auto-skip while `MediaPlayer` is still opening

## [0.5.0] - 2026-12-06

### Added
- Background next-track prefetching (`NEXT READY`) for instant, seamless transitions in playlists and Radio
- Hover tooltips on all playback, bitrate, radio, and search controls (`|<`, `▶`, `||`, `■`, `>|`, `RADIO`, `SEARCH`, `VOL`)
- Custom RiffBox `.ico` embedded in `riffbox.exe` and window/taskbar icon (`assets/riffbox.png`)

## [0.4.4] - 2026-12-06

### Fixed
- Use Windows native WinRT `MediaPlayer` (`windows::Media::Playback::MediaPlayer`) on Windows to play DASH `.m4a`, `.mp3`, `.flac`, `.ogg`, and `.wav` natively without `IMFSourceReader` or `symphonia-isomp4` issues

## [0.4.3] - 2026-12-06

### Fixed
- Decode DASH `.m4a` (`ftypdash` AAC) streams on Windows using native Windows Media Foundation (`IMFSourceReader`) into PCM `SamplesBuffer` instead of `symphonia-isomp4`
- Use perceptual quadratic volume curve so low slider percentages are audible

## [0.4.2] - 2026-12-06

### Fixed
- Download `yt-dlp` audio tracks directly via `yt-dlp` into local cache (`file://`) instead of `reqwest::get` on `googlevideo.com` URLs to prevent `error decoding response body`

## [0.4.1] - 2026-12-05

### Added
- Embedded `yt-dlp` binary directly inside release builds via `embed-ytdlp` feature so `riffbox.exe` works out-of-the-box as a single portable file
- Silent background `yt-dlp.exe` execution on Windows (`CREATE_NO_WINDOW`)

## [0.4.0] - 2026-12-05

### Added
- `QualityPreset` (`BEST`, `320k`, `192k`, `128k`) bitrate selector in `riffbox-core`, `YtDlpProvider`, and the desktop GUI
- `TorrentProvider` powered by `librqbit` for opening `magnet:` links and streaming individual FLAC/MP3/M4A/OGG/WAV files
- One-click `GET YT-DLP` installer button in the desktop GUI for full-length YouTube/SoundCloud tracks

## [0.3.3] - 2026-12-05

### Fixed
- Strip leading ID3v2 headers before MP3 decoding and route MP3 through `minimp3` instead of `symphonia-mp3` to fix `out of bounds` on Deezer streams

## [0.3.2] - 2026-12-05

### Fixed
- Enable `minimp3` feature in `rodio` and fall back to `Decoder::new_mp3` when `symphonia` hits `out of bounds` on MP3 streams

## [0.3.1] - 2026-12-05

### Fixed
- Enable full default `rodio` decoders alongside `symphonia-all` for reliable MP3/audio playback
- Surface `AudioEngine` device/decoder errors directly in the LCD status line

## [0.3.0] - 2026-12-05

### Added
- Native in-process Rust audio playback (`rodio` + `symphonia-all`) in `riffbox-gui` with real volume control, pause/resume, stop, and auto-advance
- `DeezerProvider` `AudioProvider` fallback so tracks play out-of-the-box without external `yt-dlp` or `ffplay`
- Automatic local `yt-dlp.exe` detection next to `riffbox.exe` for full-length tracks

## [0.2.2] - 2026-12-05

### Added
- `DeezerProvider` in `riffbox-providers` as an automatic fallback for track search and artist radio when MusicBrainz/ListenBrainz is unreachable
- Optional `PROXY` field (`http://` / `socks5://`) in the desktop GUI (also auto-reads `HTTPS_PROXY` / `HTTP_PROXY` env vars)

## [0.2.1] - 2026-12-05

### Fixed
- Use OS native root certificates (`rustls-tls-native-roots`) and 15s request timeouts in `MusicBrainzCatalog` and `ListenBrainzRecommender`
- Surface full HTTP/TLS error cause chain in UI status readout

## [0.2.0] - 2026-12-05

### Added
- `riffbox-gui`: Retro Hi-Fi deck desktop GUI (`eframe`/`egui`) with green LCD display, animated spectrum analyzer, transport controls, MusicBrainz search, ListenBrainz Radio recommendations, and `yt-dlp` stream resolution
- Portable Windows `.exe` (`riffbox.exe`) with static CRT and `windows_subsystem = "windows"` (no console flash)

## [0.1.0] - 2026-12-05

### Added
- Initial Cargo workspace (`riffbox-core`, `riffbox-cli`)
- Core domain types (`Track`, `AudioStream`, `RiffBoxError`) and async traits (`AudioProvider`, `Recommender`)
- GitHub Actions CI workflow (`rustfmt`, `clippy`, `test`, multi-OS release artifacts)
- GitHub Actions Release workflow for `v*` tags
- Minimalist branding assets, bilingual README (`EN` / `RU`), MIT license, and community health files
