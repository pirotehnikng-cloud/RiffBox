#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio_dsp;
mod dash;
mod library;
mod settings;
#[cfg(windows)]
mod taskbar;

use audio_dsp::{analyze_audio, id3v2_offset, EqSource, EqState, EQ_LABELS};
use eframe::egui::{self, Color32, FontFamily, FontId, RichText, Rounding, Stroke, Vec2};
use library::{export_m3u, import_m3u, FavoritesStore, HistoryStore};
use reqwest::{Client, Proxy};
use riffbox_core::{
    AudioProvider, AudioStream, MetadataCatalog, ProviderChain, QualityPreset, Recommender, Track,
};
use riffbox_providers::{
    download_ytdlp, fetch_album_cover, fetch_lyrics, fetch_podcast_episodes, is_ytdlp_available,
    parse_synced_lrc, search_radio_stations, strip_lrc_timestamps, ArchiveProvider, AudiusProvider,
    BandcampProvider, DeezerProvider, LastFmRecommender, ListenBrainzRecommender,
    LocalLibraryProvider, MusicBrainzCatalog, PromoDjProvider, SyncedLine, TorrentProvider,
    TorznabItem, YtDlpProvider,
};
use rodio::{Decoder, OutputStream, Sink, Source};
use settings::{clear_audio_cache, trim_audio_cache, AppSettings, TorrentLibrary};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

const CHASSIS_BG: Color32 = Color32::from_rgb(33, 35, 44);
const PANEL_BG: Color32 = Color32::from_rgb(20, 22, 28);
const LCD_BG: Color32 = Color32::from_rgb(9, 17, 12);
const LCD_GREEN: Color32 = Color32::from_rgb(0, 255, 102);
const LCD_DIM: Color32 = Color32::from_rgb(56, 148, 86);
const AMBER: Color32 = Color32::from_rgb(255, 176, 0);
const RUST_ACCENT: Color32 = Color32::from_rgb(224, 90, 43);
const BORDER_DARK: Color32 = Color32::from_rgb(12, 13, 18);
const BORDER_LIGHT: Color32 = Color32::from_rgb(66, 70, 86);

enum AudioCmd {
    Play(Vec<u8>, String, f32),
    Pause,
    Resume,
    Stop,
    SetVolume(f32),
    Seek(f32),
}

struct AudioEngine {
    tx: Sender<AudioCmd>,
    is_empty: Arc<AtomicBool>,
    eq: Arc<EqState>,
}

impl AudioEngine {
    fn new(
        ui_tx: Sender<AppEvent>,
        ctx: egui::Context,
        eq_enabled: bool,
        eq_gains: [f32; 10],
    ) -> Self {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let is_empty = Arc::new(AtomicBool::new(true));
        let empty_flag = Arc::clone(&is_empty);
        let eq = EqState::new(eq_enabled, eq_gains);
        let eq_thread = Arc::clone(&eq);

        std::thread::spawn(move || {
            let (_stream, handle) = match OutputStream::try_default() {
                Ok(out) => out,
                Err(err) => {
                    let msg = format!("AUDIO DEVICE ERROR: {err}");
                    let _ = ui_tx.send(AppEvent::AudioError(msg));
                    ctx.request_repaint();
                    return;
                }
            };
            let mut sink: Option<Sink> = None;

            loop {
                match rx.recv_timeout(Duration::from_millis(120)) {
                    Ok(AudioCmd::Play(mut bytes, _ext, vol)) => {
                        if let Some(old) = sink.take() {
                            old.stop();
                        }
                        if let Some(adts) = dash::dash_m4a_to_adts(&bytes) {
                            bytes = adts;
                        }
                        let offset = id3v2_offset(&bytes);
                        let trimmed = bytes[offset..].to_vec();
                        let byte_len = trimmed.len();
                        let decoded = Decoder::new(Cursor::new(trimmed.clone()))
                            .or_else(|_| Decoder::new_mp3(Cursor::new(trimmed)));
                        match decoded {
                            Ok(source) => match Sink::try_new(&handle) {
                                Ok(new_sink) => {
                                    let eq_source = EqSource::new(
                                        source.convert_samples::<f32>(),
                                        Arc::clone(&eq_thread),
                                    );
                                    new_sink.set_volume(vol);
                                    new_sink.append(eq_source);
                                    new_sink.play();
                                    empty_flag.store(false, Ordering::Relaxed);
                                    sink = Some(new_sink);

                                    let wf_tx = ui_tx.clone();
                                    let wf_ctx = ctx.clone();
                                    std::thread::spawn(move || {
                                        let analysis = analyze_audio(&bytes, 48);
                                        let _ = wf_tx.send(AppEvent::AudioAnalyzed {
                                            peaks: analysis.peaks,
                                            spectrum_slices: analysis.spectrum_slices,
                                            rms_gain: analysis.rms_gain,
                                            duration_secs: analysis.duration_secs,
                                        });
                                        wf_ctx.request_repaint();
                                    });
                                }
                                Err(err) => {
                                    empty_flag.store(true, Ordering::Relaxed);
                                    let _ = ui_tx.send(AppEvent::AudioError(format!(
                                        "AUDIO SINK ERROR: {err}"
                                    )));
                                    ctx.request_repaint();
                                }
                            },
                            Err(err) => {
                                empty_flag.store(true, Ordering::Relaxed);
                                let _ = ui_tx.send(AppEvent::AudioError(format!(
                                    "DECODE ERROR ({byte_len}B): {err}"
                                )));
                                ctx.request_repaint();
                            }
                        }
                    }
                    Ok(AudioCmd::Pause) => {
                        if let Some(s) = &sink {
                            s.pause();
                        }
                    }
                    Ok(AudioCmd::Resume) => {
                        if let Some(s) = &sink {
                            s.play();
                        }
                    }
                    Ok(AudioCmd::Stop) => {
                        if let Some(old) = sink.take() {
                            old.stop();
                        }
                        empty_flag.store(true, Ordering::Relaxed);
                    }
                    Ok(AudioCmd::SetVolume(vol)) => {
                        if let Some(s) = &sink {
                            s.set_volume(vol);
                        }
                    }
                    Ok(AudioCmd::Seek(secs)) => {
                        if let Some(s) = &sink {
                            let _ = s.try_seek(Duration::from_secs_f32(secs.max(0.0)));
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if let Some(s) = &sink {
                            empty_flag.store(s.empty(), Ordering::Relaxed);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        Self { tx, is_empty, eq }
    }

    fn update_eq(&self, enabled: bool, gains: [f32; 10]) {
        self.eq.update(enabled, gains);
    }

    fn set_output_scale(&self, scale: f32) {
        self.eq.set_output_scale(scale);
    }

    fn play(&self, bytes: Vec<u8>, ext: String, volume: f32) {
        self.is_empty.store(false, Ordering::Relaxed);
        let _ = self.tx.send(AudioCmd::Play(bytes, ext, volume));
    }

    fn pause(&self) {
        let _ = self.tx.send(AudioCmd::Pause);
    }

    fn resume(&self) {
        let _ = self.tx.send(AudioCmd::Resume);
    }

    fn stop(&self) {
        self.is_empty.store(true, Ordering::Relaxed);
        let _ = self.tx.send(AudioCmd::Stop);
    }

    fn set_volume(&self, volume: f32) {
        let _ = self.tx.send(AudioCmd::SetVolume(volume));
    }

    fn seek(&self, secs: f32) {
        let _ = self.tx.send(AudioCmd::Seek(secs));
    }

    fn is_finished(&self) -> bool {
        self.is_empty.load(Ordering::Relaxed)
    }
}

enum AppEvent {
    TracksLoaded {
        label: String,
        tracks: Result<Vec<Track>, String>,
    },
    TorrentLoaded {
        source: String,
        label: String,
        tracks: Result<Vec<Track>, String>,
    },
    TorrentSearchResults {
        query: String,
        results: Result<Vec<TorznabItem>, String>,
    },
    AudioAnalyzed {
        peaks: Vec<f32>,
        spectrum_slices: Vec<[f32; 16]>,
        rms_gain: f32,
        duration_secs: Option<u32>,
    },
    CoverLoaded(Option<Vec<u8>>),
    AudioReady {
        index: usize,
        track: Track,
        result: Result<(AudioStream, Vec<u8>), String>,
    },
    Prefetched {
        index: usize,
        result: Option<(AudioStream, Vec<u8>)>,
    },
    YtDlpInstalled(Result<String, String>),
    LyricsLoaded(Result<(String, Vec<SyncedLine>), String>),
    UpdateChecked(Result<Option<String>, String>),
    AudioError(String),
}

#[derive(PartialEq, Eq)]
enum PlayState {
    Stopped,
    Playing,
    Paused,
}

struct RiffBoxApp {
    rt: Runtime,
    audio: AudioEngine,
    tx: Sender<AppEvent>,
    rx: Receiver<AppEvent>,
    query: String,
    settings: AppSettings,
    torrent_lib: TorrentLibrary,
    favorites: FavoritesStore,
    history: HistoryStore,
    show_settings: bool,
    show_eq: bool,
    show_lyrics: bool,
    lyrics_text: String,
    synced_lyrics: Vec<SyncedLine>,
    eq_preset_name: String,
    update_status: String,
    current_audio_bytes: Option<(Vec<u8>, String)>,
    waveform: Vec<f32>,
    spectrum_slices: Vec<[f32; 16]>,
    cover_texture: Option<egui::TextureHandle>,
    torrent_results: Vec<TorznabItem>,
    playlist: Vec<Track>,
    selected: Option<usize>,
    current_index: Option<usize>,
    current_stream: Option<AudioStream>,
    play_state: PlayState,
    elapsed_secs: f32,
    last_tick: Instant,
    ytdlp_ready: bool,
    status_line: String,
    busy: bool,
    prefetch_cache: HashMap<usize, (AudioStream, Vec<u8>)>,
    prefetching: HashSet<usize>,
    played_indices: HashSet<usize>,
    autoplay_after_load: bool,
    #[cfg(windows)]
    taskbar_tx: Sender<taskbar::TaskbarAction>,
    #[cfg(windows)]
    taskbar_rx: Receiver<taskbar::TaskbarAction>,
}

impl RiffBoxApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = CHASSIS_BG;
        visuals.window_fill = CHASSIS_BG;
        visuals.extreme_bg_color = LCD_BG;
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(44, 47, 58);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(58, 62, 76);
        visuals.widgets.active.bg_fill = Color32::from_rgb(72, 77, 94);
        cc.egui_ctx.set_visuals(visuals);

        let rt = Runtime::new().expect("failed to create tokio runtime");
        let (tx, rx) = mpsc::channel();
        #[cfg(windows)]
        let (taskbar_tx, taskbar_rx) = mpsc::channel();
        let settings = AppSettings::load();
        let audio = AudioEngine::new(
            tx.clone(),
            cc.egui_ctx.clone(),
            settings.eq_enabled,
            settings.eq_gains,
        );

        Self {
            rt,
            audio,
            tx,
            rx,
            query: "Dire Straits".to_string(),
            settings,
            torrent_lib: TorrentLibrary::load(),
            favorites: FavoritesStore::load(),
            history: HistoryStore::load(),
            show_settings: false,
            show_eq: false,
            show_lyrics: false,
            lyrics_text: String::new(),
            synced_lyrics: Vec::new(),
            eq_preset_name: String::new(),
            update_status: String::new(),
            current_audio_bytes: None,
            waveform: Vec::new(),
            spectrum_slices: Vec::new(),
            cover_texture: None,
            torrent_results: Vec::new(),
            playlist: Vec::new(),
            selected: None,
            current_index: None,
            current_stream: None,
            play_state: PlayState::Stopped,
            elapsed_secs: 0.0,
            last_tick: Instant::now(),
            ytdlp_ready: is_ytdlp_available(),
            status_line: "READY - SEARCH, PASTE MAGNET, OR PRESS RADIO".to_string(),
            busy: false,
            prefetch_cache: HashMap::new(),
            prefetching: HashSet::new(),
            played_indices: HashSet::new(),
            autoplay_after_load: false,
            #[cfg(windows)]
            taskbar_tx,
            #[cfg(windows)]
            taskbar_rx,
        }
    }

    fn spawn_search(&mut self, ctx: &egui::Context) {
        let query = self.query.trim().to_string();
        if query.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.status_line = format!("SEARCHING: {}...", query.to_uppercase());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let settings = self.settings.clone();
        let saved_torrents = self.torrent_lib.search(&query);

        self.rt.spawn(async move {
            let proxy_opt =
                (!settings.proxy_url.trim().is_empty()).then_some(settings.proxy_url.as_str());
            let mut source = "NONE";
            let mut res: Result<Vec<Track>, String> =
                Err("No metadata source enabled in Settings".to_string());

            if query.starts_with("magnet:") || query.to_lowercase().ends_with(".torrent") {
                if settings.enable_torrent {
                    let tracks = TorrentProvider::list_audio_tracks(&query)
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send(AppEvent::TorrentLoaded {
                        source: query.clone(),
                        label: format!("TORRENT: {query}"),
                        tracks,
                    });
                    ctx.request_repaint();
                    return;
                } else {
                    res = Err("BitTorrent source is disabled in Settings".to_string());
                }
            } else if let Some(q) = query.strip_prefix("torrent:") {
                if !settings.enable_torrent {
                    res = Err("BitTorrent source is disabled in Settings".to_string());
                } else {
                    let found = search_torrent_candidates(&settings, q.trim(), proxy_opt).await;
                    let _ = tx.send(AppEvent::TorrentSearchResults {
                        query: q.trim().to_string(),
                        results: found,
                    });
                    ctx.request_repaint();
                    return;
                }
            } else if let Some(q) = query.strip_prefix("radio:") {
                source = "RADIO BROWSER";
                res = search_radio_stations(q.trim(), 20, proxy_opt)
                    .await
                    .map_err(|e| e.to_string());
            } else if let Some(q) = query.strip_prefix("podcast:") {
                source = "PODCAST";
                res = fetch_podcast_episodes(q.trim(), proxy_opt)
                    .await
                    .map_err(|e| e.to_string());
            } else if let Some(q) = query.strip_prefix("audius:") {
                source = "AUDIUS";
                res = match AudiusProvider::new(proxy_opt) {
                    Ok(audius) => audius
                        .search_tracks(q.trim(), 15)
                        .await
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
            } else if let Some(q) = query.strip_prefix("bandcamp:") {
                source = "BANDCAMP";
                res = match BandcampProvider::new(proxy_opt) {
                    Ok(bc) => bc
                        .search_tracks(q.trim(), 15)
                        .await
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
            } else if let Some(q) = query.strip_prefix("promodj:") {
                source = "PROMODJ";
                res = match PromoDjProvider::new(proxy_opt) {
                    Ok(pdj) => pdj
                        .search_tracks(q.trim(), 15)
                        .await
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
            } else {
                if settings.enable_torrent && settings.prefer_torrent {
                    match search_torrent_candidates(&settings, &query, proxy_opt).await {
                        Ok(items) if !items.is_empty() => {
                            let _ = tx.send(AppEvent::TorrentSearchResults {
                                query: query.clone(),
                                results: Ok(items),
                            });
                            ctx.request_repaint();
                            return;
                        }
                        Ok(_) => {
                            source = "TORRENT";
                            res = Err(format!("No torrent results for '{}'", query.trim()));
                        }
                        Err(err) => {
                            source = "TORRENT";
                            res = Err(err);
                        }
                    }
                }
                if settings.enable_musicbrainz {
                    source = "MUSICBRAINZ";
                    res = match MusicBrainzCatalog::with_proxy(proxy_opt) {
                        Ok(catalog) => catalog
                            .search_tracks(&query, 15)
                            .await
                            .map_err(|e| e.to_string()),
                        Err(e) => Err(e.to_string()),
                    };
                }
                if res.is_err() && settings.enable_deezer {
                    if let Ok(deezer) = DeezerProvider::new(proxy_opt) {
                        match deezer.search_tracks(&query, 15).await {
                            Ok(tracks) => {
                                source = "DEEZER";
                                res = Ok(tracks);
                            }
                            Err(e) => res = Err(e.to_string()),
                        }
                    }
                }
                if res.is_err() && settings.enable_audius {
                    if let Ok(audius) = AudiusProvider::new(proxy_opt) {
                        if let Ok(tracks) = audius.search_tracks(&query, 15).await {
                            if !tracks.is_empty() {
                                source = "AUDIUS";
                                res = Ok(tracks);
                            }
                        }
                    }
                }
                if res.is_err() && settings.enable_bandcamp {
                    if let Ok(bc) = BandcampProvider::new(proxy_opt) {
                        if let Ok(tracks) = bc.search_tracks(&query, 15).await {
                            if !tracks.is_empty() {
                                source = "BANDCAMP";
                                res = Ok(tracks);
                            }
                        }
                    }
                }
                if res.is_err() && settings.enable_archive {
                    if let Ok(archive) = ArchiveProvider::new(proxy_opt) {
                        if let Ok(tracks) = archive.search_tracks(&query, 15).await {
                            if !tracks.is_empty() {
                                source = "ARCHIVE.ORG";
                                res = Ok(tracks);
                            }
                        }
                    }
                }
                if res.is_err() && settings.enable_torrent && !settings.prefer_torrent {
                    match search_torrent_candidates(&settings, &query, proxy_opt).await {
                        Ok(items) if !items.is_empty() => {
                            let _ = tx.send(AppEvent::TorrentSearchResults {
                                query: query.clone(),
                                results: Ok(items),
                            });
                            ctx.request_repaint();
                            return;
                        }
                        Ok(_) if source == "NONE" => {
                            source = "TORRENT";
                            res = Err(format!("No torrent results for '{}'", query.trim()));
                        }
                        Err(err) if source == "NONE" => {
                            source = "TORRENT";
                            res = Err(err);
                        }
                        _ => {}
                    }
                }
                if settings.enable_local && !settings.local_music_dir.trim().is_empty() {
                    let local = LocalLibraryProvider::new(&settings.local_music_dir);
                    let mut local_tracks = local.scan_matching(&query, 5);
                    if !local_tracks.is_empty() {
                        match res {
                            Ok(mut online) => {
                                local_tracks.append(&mut online);
                                res = Ok(local_tracks);
                            }
                            Err(_) => {
                                source = "LOCAL";
                                res = Ok(local_tracks);
                            }
                        }
                    }
                }
                if settings.enable_torrent && !saved_torrents.is_empty() {
                    let mut tor = saved_torrents;
                    tor.truncate(10);
                    match res {
                        Ok(mut online) => {
                            tor.append(&mut online);
                            res = Ok(tor);
                        }
                        Err(_) => {
                            source = "TORRENTS";
                            res = Ok(tor);
                        }
                    }
                }
            }

            let _ = tx.send(AppEvent::TracksLoaded {
                label: format!("{source}: {query}"),
                tracks: res,
            });
            ctx.request_repaint();
        });
    }

    fn spawn_radio(&mut self, ctx: &egui::Context) {
        if self.busy {
            return;
        }
        let seed_artist = self
            .current_index
            .or(self.selected)
            .and_then(|idx| self.playlist.get(idx))
            .map(|t| t.artist.clone())
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| self.query.trim().to_string());

        if seed_artist.is_empty() {
            self.status_line = "ENTER AN ARTIST OR SELECT A TRACK FOR RADIO".to_string();
            return;
        }

        self.busy = true;
        self.status_line = format!("TUNING RADIO: {}...", seed_artist.to_uppercase());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let settings = self.settings.clone();

        self.rt.spawn(async move {
            let proxy_opt =
                (!settings.proxy_url.trim().is_empty()).then_some(settings.proxy_url.as_str());
            let clean_artist = seed_artist
                .split(" feat.")
                .next()
                .unwrap_or(&seed_artist)
                .split(" (feat.")
                .next()
                .unwrap_or(&seed_artist)
                .trim()
                .to_string();

            let seed = Track {
                mbid: None,
                title: String::new(),
                artist: clean_artist.clone(),
                album: None,
                duration_secs: None,
            };
            let mut combined: Vec<Track> = Vec::new();
            let mut sources: Vec<&str> = Vec::new();
            let mut last_err: Option<String> = None;

            if !settings.lastfm_api_key.trim().is_empty() {
                match LastFmRecommender::new(&settings.lastfm_api_key, proxy_opt) {
                    Ok(lfm) => match lfm.recommend(std::slice::from_ref(&seed), 15).await {
                        Ok(tracks) if !tracks.is_empty() => {
                            sources.push("LAST.FM");
                            merge_unique_tracks(&mut combined, tracks, 15);
                        }
                        Ok(_) => {}
                        Err(e) => last_err = Some(e.to_string()),
                    },
                    Err(e) => last_err = Some(e.to_string()),
                }
            }

            if combined.len() < 15 && settings.enable_musicbrainz {
                match ListenBrainzRecommender::with_proxy(proxy_opt) {
                    Ok(rec) => match rec.recommend(std::slice::from_ref(&seed), 15).await {
                        Ok(tracks) if !tracks.is_empty() => {
                            sources.push("LISTENBRAINZ");
                            merge_unique_tracks(&mut combined, tracks, 15);
                        }
                        Ok(_) => {}
                        Err(e) => last_err = Some(e.to_string()),
                    },
                    Err(e) => last_err = Some(e.to_string()),
                }
            }

            if combined.len() < 15 && settings.enable_deezer {
                if let Ok(deezer) = DeezerProvider::new(proxy_opt) {
                    match deezer.recommend(std::slice::from_ref(&seed), 15).await {
                        Ok(tracks) if !tracks.is_empty() => {
                            sources.push("DEEZER");
                            merge_unique_tracks(&mut combined, tracks, 15);
                        }
                        Ok(_) => {}
                        Err(e) => last_err = Some(e.to_string()),
                    }
                    if combined.len() < 10 {
                        if let Ok(tracks) = deezer.search_tracks(&clean_artist, 15).await {
                            if !tracks.is_empty() {
                                if !sources.contains(&"DEEZER") {
                                    sources.push("DEEZER");
                                }
                                merge_unique_tracks(&mut combined, tracks, 15);
                            }
                        }
                    }
                }
            }

            let source = if sources.is_empty() {
                "RADIO".to_string()
            } else {
                sources.join("+")
            };
            let res = if combined.is_empty() {
                Err(last_err.unwrap_or_else(|| "No recommendations found".to_string()))
            } else {
                Ok(combined)
            };

            let _ = tx.send(AppEvent::TracksLoaded {
                label: format!("{source}: {clean_artist}"),
                tracks: res,
            });
            ctx.request_repaint();
        });
    }

    fn play_index(&mut self, index: usize, ctx: &egui::Context) {
        let Some(track) = self.playlist.get(index).cloned() else {
            return;
        };
        self.audio.stop();
        self.selected = Some(index);
        self.current_index = Some(index);
        self.played_indices.insert(index);
        self.current_stream = None;
        self.elapsed_secs = 0.0;

        if let Some((stream, bytes)) = self.prefetch_cache.remove(&index) {
            let vol = (self.settings.volume as f32 / 100.0).powi(2);
            let ext = guess_ext(&stream);
            self.audio.play(bytes, ext, vol);
            self.play_state = PlayState::Playing;
            self.last_tick = Instant::now();
            self.status_line = format!(
                "PLAYING [{}]: {} - {}",
                stream.provider.to_uppercase(),
                track.artist,
                track.title
            );
            self.current_stream = Some(stream);
            self.schedule_prefetch(ctx, index + 1, 3);
            return;
        }

        self.play_state = PlayState::Stopped;
        self.busy = true;
        self.status_line = format!("LOADING AUDIO: {} - {}...", track.artist, track.title);

        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let settings = self.settings.clone();

        self.rt.spawn(async move {
            let proxy_opt =
                (!settings.proxy_url.trim().is_empty()).then_some(settings.proxy_url.as_str());
            let result = match resolve_track_smart(&settings, proxy_opt, &track).await {
                Ok(stream) => download_audio(&stream.uri, proxy_opt)
                    .await
                    .map(|bytes| (stream, bytes)),
                Err(e) => Err(e.to_string()),
            };

            let _ = tx.send(AppEvent::AudioReady {
                index,
                track,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn schedule_prefetch(&mut self, ctx: &egui::Context, start_idx: usize, count: usize) {
        let end = (start_idx + count).min(self.playlist.len());
        for idx in start_idx..end {
            if self.prefetching.len() >= 2 {
                break;
            }
            if self.prefetch_cache.contains_key(&idx) || self.prefetching.contains(&idx) {
                continue;
            }
            let Some(track) = self.playlist.get(idx).cloned() else {
                continue;
            };
            if track.mbid.as_deref().is_some_and(|m| {
                m.starts_with("torrent:")
                    || m.starts_with("radio:")
                    || m.starts_with("podcast:")
            }) {
                continue;
            }

            self.prefetching.insert(idx);
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            let settings = self.settings.clone();

            self.rt.spawn(async move {
                let proxy_opt =
                    (!settings.proxy_url.trim().is_empty()).then_some(settings.proxy_url.as_str());
                let result = match resolve_track_smart(&settings, proxy_opt, &track).await {
                    Ok(stream) => download_audio(&stream.uri, proxy_opt)
                        .await
                        .ok()
                        .map(|bytes| (stream, bytes)),
                    Err(_) => None,
                };

                let _ = tx.send(AppEvent::Prefetched { index: idx, result });
                ctx.request_repaint();
            });
        }
    }

    fn pick_next_index(&self, curr: usize) -> Option<usize> {
        let unplayed: Vec<usize> = (0..self.playlist.len())
            .filter(|i| *i != curr && !self.played_indices.contains(i))
            .collect();
        if unplayed.is_empty() {
            return None;
        }
        if !self.settings.shuffle {
            return unplayed
                .iter()
                .copied()
                .find(|&i| i > curr)
                .or_else(|| unplayed.first().copied());
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as usize)
            .unwrap_or(1);
        Some(unplayed[nanos % unplayed.len()])
    }

    fn advance_or_refresh_radio(&mut self, ctx: &egui::Context) {
        if let Some(idx) = self.current_index.or(self.selected) {
            if let Some(next_idx) = self.pick_next_index(idx) {
                self.play_index(next_idx, ctx);
                return;
            }
        }
        self.audio.stop();
        self.play_state = PlayState::Stopped;
        self.elapsed_secs = 0.0;
        if !self.playlist.is_empty() {
            self.autoplay_after_load = true;
            self.spawn_radio(ctx);
        } else {
            self.status_line = "PLAYLIST FINISHED".to_string();
        }
    }

    fn spawn_open_torrent(&mut self, ctx: &egui::Context, source: String) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_line = format!("OPENING TORRENT: {source}...");
        let tx = self.tx.clone();
        let ctx = ctx.clone();

        self.rt.spawn(async move {
            let tracks = TorrentProvider::list_audio_tracks(&source)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::TorrentLoaded {
                source: source.clone(),
                label: format!("TORRENT: {source}"),
                tracks,
            });
            ctx.request_repaint();
        });
    }

    fn spawn_download_ytdlp(&mut self, ctx: &egui::Context) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_line = "DOWNLOADING YT-DLP FOR FULL TRACKS...".to_string();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let proxy = self.settings.proxy_url.clone();

        self.rt.spawn(async move {
            let proxy_opt = (!proxy.trim().is_empty()).then_some(proxy.as_str());
            let res = download_ytdlp(proxy_opt)
                .await
                .map(|p| p.to_string_lossy().into_owned())
                .map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::YtDlpInstalled(res));
            ctx.request_repaint();
        });
    }

    fn process_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                AppEvent::TracksLoaded { label, tracks } => {
                    self.busy = false;
                    self.prefetch_cache.clear();
                    self.prefetching.clear();
                    self.played_indices.clear();
                    match tracks {
                        Ok(list) => {
                            let count = list.len();
                            self.playlist = list;
                            self.selected = if count > 0 { Some(0) } else { None };
                            self.status_line = format!("{label} ({count} TRACKS)");
                            if self.autoplay_after_load {
                                self.autoplay_after_load = false;
                                if count > 0 {
                                    self.play_index(0, ctx);
                                    continue;
                                }
                            }
                            if count > 0 {
                                self.schedule_prefetch(ctx, 0, 3);
                            }
                        }
                        Err(err) => {
                            self.autoplay_after_load = false;
                            self.status_line = format!("ERROR: {err}");
                        }
                    }
                }
                AppEvent::TorrentLoaded {
                    source,
                    label,
                    tracks,
                } => {
                    self.busy = false;
                    self.torrent_results.clear();
                    self.prefetch_cache.clear();
                    self.prefetching.clear();
                    self.played_indices.clear();
                    match tracks {
                        Ok(list) => {
                            let count = list.len();
                            self.torrent_lib.upsert(source, list.clone());
                            self.playlist = list;
                            self.selected = if count > 0 { Some(0) } else { None };
                            self.status_line = format!("{label} ({count} TRACKS, SAVED)");
                        }
                        Err(err) => {
                            self.status_line = format!("ERROR: {err}");
                        }
                    }
                }
                AppEvent::TorrentSearchResults { query, results } => {
                    self.busy = false;
                    match results {
                        Ok(items) => {
                            let count = items.len();
                            self.torrent_results = items;
                            self.playlist.clear();
                            self.selected = None;
                            self.status_line = format!(
                                "TORRENTS FOR '{}': {} FOUND (CLICK TO OPEN)",
                                query.to_uppercase(),
                                count
                            );
                        }
                        Err(err) => {
                            self.status_line = format!("ERROR: {err}");
                        }
                    }
                }
                AppEvent::AudioAnalyzed {
                    peaks,
                    spectrum_slices,
                    rms_gain,
                    duration_secs,
                } => {
                    self.waveform = peaks;
                    self.spectrum_slices = spectrum_slices;
                    let scale = if self.settings.normalize_volume {
                        rms_gain
                    } else {
                        1.0
                    };
                    self.audio.set_output_scale(scale);
                    if let (Some(idx), Some(secs)) = (self.current_index, duration_secs) {
                        if let Some(track) = self.playlist.get_mut(idx) {
                            if track.duration_secs.is_none() {
                                track.duration_secs = Some(secs);
                            }
                        }
                    }
                }
                AppEvent::CoverLoaded(opt_bytes) => {
                    self.cover_texture = opt_bytes.and_then(|bytes| {
                        let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
                        let size = [img.width() as usize, img.height() as usize];
                        let color_img =
                            egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                        Some(ctx.load_texture(
                            "album_cover",
                            color_img,
                            egui::TextureOptions::LINEAR,
                        ))
                    });
                }
                AppEvent::AudioReady {
                    index,
                    track,
                    result,
                } => {
                    self.busy = false;
                    match result {
                        Ok((stream, bytes)) if bytes.len() < 256 => {
                            let _ = stream;
                            self.play_state = PlayState::Stopped;
                            self.status_line = "PLAY FAILED: empty audio buffer".to_string();
                        }
                        Ok((stream, bytes)) => {
                            trim_audio_cache(25);
                            self.waveform.clear();
                            self.spectrum_slices.clear();
                            self.cover_texture = None;
                            self.synced_lyrics.clear();
                            self.audio.set_output_scale(1.0);
                            let vol = (self.settings.volume as f32 / 100.0).powi(2);
                            let ext = guess_ext(&stream);
                            self.history.record(&track);
                            self.current_audio_bytes = Some((bytes.clone(), ext.clone()));
                            self.audio.play(bytes, ext, vol);
                            self.current_index = Some(index);
                            self.play_state = PlayState::Playing;
                            self.elapsed_secs = 0.0;
                            self.last_tick = Instant::now();
                            self.status_line = format!(
                                "PLAYING [{}]: {} - {}",
                                stream.provider.to_uppercase(),
                                track.artist,
                                track.title
                            );
                            self.current_stream = Some(stream);
                            self.schedule_prefetch(ctx, index + 1, 3);

                            // Fetch album cover (and lyrics if Lyrics panel is open)
                            let cov_tx = self.tx.clone();
                            let cov_ctx = ctx.clone();
                            let cov_artist = track.artist.clone();
                            let cov_title = track.title.clone();
                            let proxy_url = self.settings.proxy_url.clone();
                            let load_lyr = self.show_lyrics;
                            self.rt.spawn(async move {
                                let proxy_opt =
                                    (!proxy_url.trim().is_empty()).then_some(proxy_url.as_str());
                                let cover = fetch_album_cover(&cov_artist, &cov_title, proxy_opt)
                                    .await;
                                let _ = cov_tx.send(AppEvent::CoverLoaded(cover));
                                if load_lyr {
                                    let res = fetch_lyrics_payload(&cov_artist, &cov_title, proxy_opt)
                                        .await;
                                    let _ = cov_tx.send(AppEvent::LyricsLoaded(res));
                                }
                                cov_ctx.request_repaint();
                            });
                        }
                        Err(err) => {
                            self.play_state = PlayState::Stopped;
                            self.status_line = format!("PLAY FAILED: {err}");
                        }
                    }
                }
                AppEvent::Prefetched { index, result } => {
                    self.prefetching.remove(&index);
                    if let Some((stream, bytes)) = result {
                        if self.prefetch_cache.len() >= 6 {
                            if let Some(&oldest) = self.prefetch_cache.keys().min() {
                                self.prefetch_cache.remove(&oldest);
                            }
                        }
                        self.prefetch_cache.insert(index, (stream, bytes));
                    }
                    if let Some(curr) = self.current_index {
                        self.schedule_prefetch(ctx, curr + 1, 3);
                    } else if !self.playlist.is_empty() {
                        self.schedule_prefetch(ctx, 0, 3);
                    }
                }
                AppEvent::YtDlpInstalled(res) => {
                    self.busy = false;
                    match res {
                        Ok(path) => {
                            self.ytdlp_ready = true;
                            self.status_line = format!("YT-DLP INSTALLED: {path}");
                        }
                        Err(err) => {
                            self.status_line = format!("YT-DLP DOWNLOAD FAILED: {err}");
                        }
                    }
                }
                AppEvent::LyricsLoaded(res) => match res {
                    Ok((text, synced)) => {
                        self.lyrics_text = text;
                        self.synced_lyrics = synced;
                    }
                    Err(err) => {
                        self.synced_lyrics.clear();
                        self.lyrics_text = format!("Текст не найден: {err}");
                    }
                },
                AppEvent::UpdateChecked(res) => match res {
                    Ok(Some(tag)) => {
                        self.update_status = format!("Доступна новая версия: {tag}");
                    }
                    Ok(None) => {
                        self.update_status = "У вас последняя версия.".to_string();
                    }
                    Err(err) => {
                        self.update_status = format!("Ошибка проверки: {err}");
                    }
                },
                AppEvent::AudioError(err) => {
                    self.busy = false;
                    self.play_state = PlayState::Stopped;
                    self.status_line = err;
                }
            }
        }
    }

    fn draw_settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let mut changed = false;
        let mut close_now = false;
        let mut clear_cache_clicked = false;

        let side_bg = apply_theme(ctx, &self.settings.theme);
        egui::SidePanel::right("riffbox_settings_panel")
            .resizable(true)
            .default_width(370.0)
            .min_width(310.0)
            .frame(
                egui::Frame::none()
                    .fill(side_bg)
                    .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                    .inner_margin(egui::Margin::same(10.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("SETTINGS")
                            .font(FontId::new(13.0, FontFamily::Monospace))
                            .strong()
                            .color(RUST_ACCENT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if deck_btn(ui, "✕", false)
                            .on_hover_text("Закрыть панель настроек")
                            .clicked()
                        {
                            close_now = true;
                        }
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.label(
                        RichText::new("ИСТОЧНИКИ (SOURCES)")
                            .font(FontId::new(12.0, FontFamily::Monospace))
                            .strong()
                            .color(AMBER),
                    );
                    ui.add_space(4.0);
                        changed |= ui
                            .checkbox(
                                &mut self.settings.enable_musicbrainz,
                                RichText::new("MusicBrainz / ListenBrainz (каталог и радио)")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.settings.enable_deezer,
                                RichText::new("Deezer (поиск, радио и резервное превью)")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.settings.enable_ytdlp,
                                RichText::new("YouTube через yt-dlp (полные треки)")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.settings.enable_soundcloud,
                                RichText::new("SoundCloud через yt-dlp (инди, ремиксы, MP3)")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.settings.enable_audius,
                                RichText::new("Audius (320 kbps MP3, поиск 'audius:запрос')")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.settings.enable_bandcamp,
                                RichText::new("Bandcamp (инди/рок, поиск 'bandcamp:запрос')")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.settings.enable_promodj,
                                RichText::new("PromoDJ (русская электроника, 'promodj:запрос')")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.settings.enable_archive,
                                RichText::new("Internet Archive / archive.org (концерты, FLAC/MP3)")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.settings.enable_local,
                                RichText::new("Локальная папка с музыкой (FLAC / MP3 / M4A)")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.settings.enable_torrent,
                                RichText::new("BitTorrent / librqbit (автопоиск + magnet/.torrent, FLAC / 320k)")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        if self.settings.enable_torrent {
                            changed |= ui
                                .checkbox(
                                    &mut self.settings.prefer_torrent,
                                    RichText::new("  Искать торренты первыми (встроенный поиск без Torznab)")
                                        .color(Color32::from_gray(215)),
                                )
                                .changed();
                        }

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("MUSIC DIR")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(LCD_DIM),
                            );
                            if deck_btn(ui, "📂", false)
                                .on_hover_text("Выбрать папку с локальной музыкой")
                                .clicked()
                            {
                                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                    self.settings.local_music_dir =
                                        folder.to_string_lossy().into_owned();
                                    changed = true;
                                }
                            }
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.settings.local_music_dir)
                                        .desired_width(ui.available_width())
                                        .hint_text("C:\\Users\\...\\Music"),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(4.0);

                        ui.label(
                            RichText::new("СЕТЬ И КЭШ (NETWORK & CACHE)")
                                .font(FontId::new(12.0, FontFamily::Monospace))
                                .strong()
                                .color(AMBER),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("PROXY")
                                    .font(FontId::new(11.5, FontFamily::Monospace))
                                    .color(LCD_DIM),
                            );
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.settings.proxy_url)
                                        .desired_width(ui.available_width())
                                        .hint_text("http://127.0.0.1:port or socks5://..."),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("LAST.FM KEY")
                                    .font(FontId::new(11.5, FontFamily::Monospace))
                                    .color(LCD_DIM),
                            );
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.settings.lastfm_api_key)
                                        .desired_width(ui.available_width())
                                        .hint_text("optional free API key for Russian Radio"),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("TORRENT DIR")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(LCD_DIM),
                            );
                            if deck_btn(ui, "📂", false)
                                .on_hover_text("Выбрать папку для сохранения торрентов")
                                .clicked()
                            {
                                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                    self.settings.torrent_dir =
                                        folder.to_string_lossy().into_owned();
                                    changed = true;
                                }
                            }
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.settings.torrent_dir)
                                        .desired_width(ui.available_width())
                                        .hint_text("optional permanent folder for FLAC/MP3"),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("TORZNAB URL")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(LCD_DIM),
                            );
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.settings.torznab_url)
                                        .desired_width(ui.available_width())
                                        .hint_text("Prowlarr/Jackett/Bitmagnet API URL"),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("TORZNAB KEY")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(LCD_DIM),
                            );
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.settings.torznab_api_key)
                                        .desired_width(ui.available_width())
                                        .hint_text("optional Torznab API key"),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("RUTRACKER")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(LCD_DIM),
                            );
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.settings.rutracker_user)
                                        .desired_width(110.0)
                                        .hint_text("login"),
                                )
                                .on_hover_text("Опциональный логин RuTracker")
                                .changed()
                            {
                                changed = true;
                            }
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.settings.rutracker_pass)
                                        .password(true)
                                        .desired_width(ui.available_width())
                                        .hint_text("password"),
                                )
                                .on_hover_text("Опциональный пароль RuTracker")
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.add_space(6.0);
                        changed |= ui
                            .checkbox(
                                &mut self.settings.normalize_volume,
                                RichText::new("Нормализация громкости (ReplayGain)")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "CROSSFADE {:.1}s",
                                    self.settings.crossfade_secs
                                ))
                                .font(FontId::new(11.0, FontFamily::Monospace))
                                .color(LCD_DIM),
                            );
                            changed |= ui
                                .add(
                                    egui::Slider::new(&mut self.settings.crossfade_secs, 0.0..=5.0)
                                        .show_value(false),
                                )
                                .on_hover_text("Плавное затухание и нарастание треков (секунды)")
                                .changed();
                        });
                        changed |= ui
                            .checkbox(
                                &mut self.settings.clear_cache_on_exit,
                                RichText::new("Очищать кэш при выходе (не копить треки)")
                                    .color(Color32::from_gray(235)),
                            )
                            .changed();
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("THEME")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(LCD_DIM),
                            );
                            for (id, label) in [
                                ("classic", "DARK"),
                                ("lcd", "LCD"),
                                ("amber", "AMBER"),
                                ("light", "LIGHT"),
                            ] {
                                if deck_btn(ui, label, self.settings.theme == id)
                                    .on_hover_text(format!("Тема оформления: {label}"))
                                    .clicked()
                                {
                                    self.settings.theme = id.to_string();
                                    changed = true;
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if deck_btn(ui, "CLEAR AUDIO CACHE", false)
                                .on_hover_text("Удалить скачанные треки из временного кэша")
                                .clicked()
                            {
                                clear_cache_clicked = true;
                            }
                            if deck_btn(ui, "CHECK UPDATES", false)
                                .on_hover_text("Проверить новую версию на GitHub Releases")
                                .clicked()
                            {
                                self.update_status = "Проверка...".to_string();
                                let tx = self.tx.clone();
                                let ctx_c = ctx.clone();
                                let proxy_url = self.settings.proxy_url.clone();
                                self.rt.spawn(async move {
                                    let proxy_opt = (!proxy_url.trim().is_empty())
                                        .then_some(proxy_url.as_str());
                                    let res = check_github_update(proxy_opt).await;
                                    let _ = tx.send(AppEvent::UpdateChecked(res));
                                    ctx_c.request_repaint();
                                });
                            }
                        });
                        if !self.update_status.is_empty() {
                            ui.label(
                                RichText::new(&self.update_status)
                                    .font(FontId::new(10.5, FontFamily::Monospace))
                                    .color(LCD_GREEN),
                            );
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(4.0);

                        ui.label(
                            RichText::new("О ПРОГРАММЕ (ABOUT)")
                                .font(FontId::new(12.0, FontFamily::Monospace))
                                .strong()
                                .color(AMBER),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "RiffBox v{} — Open-source Rust music player",
                                env!("CARGO_PKG_VERSION")
                            ))
                            .font(FontId::new(11.5, FontFamily::Monospace))
                            .color(LCD_GREEN),
                        );
                        ui.label(
                            RichText::new(
                                "License: MIT • YouTube AAC ~130 kbps max; FLAC/320k via BitTorrent & Archive.org.",
                            )
                            .font(FontId::new(10.5, FontFamily::Monospace))
                            .color(Color32::LIGHT_GRAY),
                        );
                        ui.hyperlink_to(
                            "github.com/pirotehnikng-cloud/RiffBox",
                            "https://github.com/pirotehnikng-cloud/RiffBox",
                        );
                });
            });

        if clear_cache_clicked {
            self.prefetch_cache.clear();
            let removed = clear_audio_cache();
            self.status_line = format!("CACHE CLEARED ({removed} FILES)");
        }
        if changed {
            self.settings.save();
        }
        if close_now {
            self.show_settings = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(680.0, 740.0)));
        }
    }
}

impl Drop for RiffBoxApp {
    fn drop(&mut self) {
        self.audio.stop();
        if self.settings.clear_cache_on_exit {
            let _ = clear_audio_cache();
        }
    }
}

async fn resolve_track_smart(
    settings: &AppSettings,
    proxy_opt: Option<&str>,
    track: &Track,
) -> Result<AudioStream, riffbox_core::RiffBoxError> {
    if let Some(mbid) = track.mbid.as_deref() {
        if mbid.starts_with("torrent:") && settings.enable_torrent {
            let p = TorrentProvider::with_download_dir(Some(&settings.torrent_dir));
            if let Some(s) = p.resolve_with_quality(track, settings.quality).await? {
                return Ok(s);
            }
        } else if let Some(url) = mbid
            .strip_prefix("radio:")
            .or_else(|| mbid.strip_prefix("podcast:"))
        {
            return Ok(AudioStream {
                provider: if mbid.starts_with("podcast:") {
                    "podcast".to_string()
                } else {
                    "radio".to_string()
                },
                uri: url.to_string(),
                codec: Some("mp3".to_string()),
                bitrate_kbps: None,
            });
        } else if mbid.starts_with("audius:") && settings.enable_audius {
            if let Ok(p) = AudiusProvider::new(proxy_opt) {
                if let Some(s) = p.resolve_with_quality(track, settings.quality).await? {
                    return Ok(s);
                }
            }
        } else if mbid.starts_with("bandcamp:") && settings.enable_bandcamp {
            if let Ok(p) = BandcampProvider::new(proxy_opt) {
                if let Some(s) = p.resolve_with_quality(track, settings.quality).await? {
                    return Ok(s);
                }
            }
        } else if mbid.starts_with("promodj:") && settings.enable_promodj {
            if let Ok(p) = PromoDjProvider::new(proxy_opt) {
                if let Some(s) = p.resolve_with_quality(track, settings.quality).await? {
                    return Ok(s);
                }
            }
        } else if mbid.starts_with("archive:") && settings.enable_archive {
            if let Ok(p) = ArchiveProvider::new(proxy_opt) {
                if let Some(s) = p.resolve_with_quality(track, settings.quality).await? {
                    return Ok(s);
                }
            }
        }
    }

    let chain = ProviderChain::new(build_providers(settings, proxy_opt));
    chain.resolve_with_quality(track, settings.quality).await
}

fn merge_unique_tracks(dst: &mut Vec<Track>, incoming: Vec<Track>, max_len: usize) {
    for track in incoming {
        if dst.len() >= max_len {
            break;
        }
        let dup = dst.iter().any(|existing| {
            existing.artist.eq_ignore_ascii_case(&track.artist)
                && existing.title.eq_ignore_ascii_case(&track.title)
        });
        if !dup {
            dst.push(track);
        }
    }
}

fn build_providers(settings: &AppSettings, proxy_opt: Option<&str>) -> Vec<Box<dyn AudioProvider>> {
    let mut providers: Vec<Box<dyn AudioProvider>> = Vec::new();
    if settings.enable_local && !settings.local_music_dir.trim().is_empty() {
        providers.push(Box::new(LocalLibraryProvider::new(
            &settings.local_music_dir,
        )));
    }
    if settings.enable_torrent {
        providers.push(Box::new(TorrentProvider::with_download_dir(Some(
            &settings.torrent_dir,
        ))));
    }
    if settings.enable_ytdlp {
        providers.push(Box::new(YtDlpProvider::with_proxy(proxy_opt)));
    }
    if settings.enable_soundcloud {
        providers.push(Box::new(YtDlpProvider::soundcloud(proxy_opt)));
    }
    if settings.enable_deezer {
        if let Ok(deezer) = DeezerProvider::new(proxy_opt) {
            providers.push(Box::new(deezer));
        }
    }
    providers
}

async fn download_audio(uri: &str, proxy_url: Option<&str>) -> Result<Vec<u8>, String> {
    if let Some(path) = uri.strip_prefix("file://") {
        return std::fs::read(path).map_err(|e| e.to_string());
    }
    let mut builder = Client::builder().timeout(Duration::from_secs(30));
    if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        let proxy = Proxy::all(url).map_err(|e| e.to_string())?;
        builder = builder.proxy(proxy);
    }
    let client = builder.build().map_err(|e| e.to_string())?;
    let resp = client.get(uri).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("audio stream HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    Ok(bytes.to_vec())
}

fn guess_ext(stream: &AudioStream) -> String {
    if let Some(path) = stream.uri.strip_prefix("file://") {
        if let Some(ext) = std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
        {
            return ext.to_lowercase();
        }
    }
    match stream.codec.as_deref() {
        Some(c) if c.contains("mp4") || c.contains("aac") => "m4a".to_string(),
        Some(c) if c.contains("flac") => "flac".to_string(),
        Some(c) if c.contains("vorbis") || c.contains("ogg") => "ogg".to_string(),
        _ => "mp3".to_string(),
    }
}

fn format_mm_ss(secs: u32) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

fn draw_seek_bar(ui: &mut egui::Ui, progress: f32, can_seek: bool) -> Option<f32> {
    let desired = Vec2::new(ui.available_width(), 12.0);
    let sense = if can_seek {
        egui::Sense::click_and_drag()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, Rounding::same(2.0), LCD_BG);
    painter.rect_stroke(rect, Rounding::same(2.0), Stroke::new(1.0_f32, BORDER_DARK));

    let fill_w = (rect.width() - 4.0) * progress.clamp(0.0, 1.0);
    if fill_w > 1.0 {
        let fill_rect = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 2.0, rect.top() + 2.0),
            egui::pos2(rect.left() + 2.0 + fill_w, rect.bottom() - 2.0),
        );
        painter.rect_filled(fill_rect, Rounding::same(1.0), LCD_GREEN);
    }

    if can_seek {
        let knob_x = (rect.left() + 2.0 + fill_w).clamp(rect.left() + 4.0, rect.right() - 4.0);
        painter.circle_filled(egui::pos2(knob_x, rect.center().y), 4.5, AMBER);
    }

    if can_seek && (resp.clicked() || resp.dragged()) {
        if let Some(pos) = resp.interact_pointer_pos() {
            let ratio = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            return Some(ratio);
        }
    }
    None
}

fn draw_live_spectrum(
    ui: &mut egui::Ui,
    slices: &[[f32; 16]],
    progress: f32,
    playing: bool,
) -> bool {
    let desired = Vec2::new(164.0, 38.0);
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, Rounding::same(2.0), LCD_BG);
    painter.rect_stroke(rect, Rounding::same(2.0), Stroke::new(1.0_f32, BORDER_DARK));

    let slice = if playing && !slices.is_empty() {
        let idx = ((progress.clamp(0.0, 0.999)) * slices.len() as f32) as usize;
        slices.get(idx).copied().unwrap_or([0.08; 16])
    } else {
        [0.08; 16]
    };

    let bars = 16;
    let bar_w = (rect.width() - 8.0) / bars as f32;
    for (i, &level) in slice.iter().enumerate() {
        let h = (rect.height() - 6.0) * level.clamp(0.06, 1.0);
        let x0 = rect.left() + 4.0 + i as f32 * bar_w;
        let x1 = (x0 + bar_w - 2.0).max(x0 + 1.0);
        let y1 = rect.bottom() - 3.0;
        let y0 = y1 - h;
        let color = if level > 0.78 {
            RUST_ACCENT
        } else if level > 0.50 {
            AMBER
        } else {
            LCD_GREEN
        };
        painter.rect_filled(
            egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1)),
            Rounding::ZERO,
            color,
        );
    }
    resp.on_hover_text("Живой 16-полосный спектр (клик: переключить на волну)")
        .clicked()
}

fn draw_waveform(ui: &mut egui::Ui, peaks: &[f32], progress: f32, can_seek: bool) -> Option<f32> {
    let desired = Vec2::new(164.0, 38.0);
    let sense = if can_seek {
        egui::Sense::click_and_drag()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, Rounding::same(2.0), LCD_BG);
    painter.rect_stroke(rect, Rounding::same(2.0), Stroke::new(1.0_f32, BORDER_DARK));

    let bars = if peaks.is_empty() { 48 } else { peaks.len() };
    let bar_w = (rect.width() - 8.0) / bars as f32;
    let mid_y = rect.center().y;
    let max_half_h = (rect.height() - 8.0) * 0.5;

    for i in 0..bars {
        let level = peaks.get(i).copied().unwrap_or(0.08).clamp(0.05, 1.0);
        let half_h = (max_half_h * level).max(1.5);
        let x0 = rect.left() + 4.0 + i as f32 * bar_w;
        let x1 = (x0 + bar_w - 1.0).max(x0 + 1.0);
        let ratio = i as f32 / bars as f32;
        let color = if peaks.is_empty() {
            Color32::from_rgb(28, 60, 40)
        } else if ratio <= progress {
            if level > 0.8 {
                RUST_ACCENT
            } else {
                AMBER
            }
        } else {
            LCD_GREEN
        };
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x0, mid_y - half_h),
                egui::pos2(x1, mid_y + half_h),
            ),
            Rounding::ZERO,
            color,
        );
    }

    if can_seek {
        let resp = resp.on_hover_text("Волна трека (клик для перемотки)");
        if resp.clicked() || resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                return Some(((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0));
            }
        }
    } else {
        resp.on_hover_text("Реальная форма волны текущего трека");
    }
    None
}

fn deck_btn(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let fill = if active {
        Color32::from_rgb(66, 72, 90)
    } else {
        Color32::from_rgb(45, 48, 60)
    };
    let text_color = if active {
        AMBER
    } else {
        Color32::from_gray(230)
    };
    let button = egui::Button::new(RichText::new(label).monospace().strong().color(text_color))
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
        .rounding(Rounding::same(2.0));
    ui.add(button)
}

impl eframe::App for RiffBoxApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(windows)]
        {
            taskbar::init_once(self.taskbar_tx.clone(), ctx.clone());
            while let Ok(action) = self.taskbar_rx.try_recv() {
                match action {
                    taskbar::TaskbarAction::Prev => {
                        if let Some(idx) = self.current_index.or(self.selected) {
                            if idx > 0 {
                                self.play_index(idx - 1, ctx);
                            }
                        }
                    }
                    taskbar::TaskbarAction::PlayPause => match self.play_state {
                        PlayState::Playing => {
                            self.audio.pause();
                            self.play_state = PlayState::Paused;
                        }
                        PlayState::Paused => {
                            self.audio.resume();
                            self.play_state = PlayState::Playing;
                        }
                        PlayState::Stopped => {
                            if let Some(idx) = self.selected.or(self.current_index) {
                                self.play_index(idx, ctx);
                            }
                        }
                    },
                    taskbar::TaskbarAction::Next => {
                        self.advance_or_refresh_radio(ctx);
                    }
                }
            }
        }
        self.process_events(ctx);
        self.draw_settings_window(ctx);

        let dropped_torrent = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.as_ref())
                .find(|p| {
                    p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("torrent"))
                })
                .map(|p| p.to_string_lossy().into_owned())
        });
        if let Some(path) = dropped_torrent {
            self.spawn_open_torrent(ctx, path);
        }

        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32();
        self.last_tick = now;

        let current_track = self
            .current_index
            .and_then(|i| self.playlist.get(i))
            .cloned();
        let total_secs = current_track
            .as_ref()
            .and_then(|t| t.duration_secs)
            .unwrap_or(0);

        if self.play_state == PlayState::Playing {
            self.elapsed_secs += dt;
            if self.settings.crossfade_secs > 0.1 && total_secs > 4 {
                let fade = self.settings.crossfade_secs;
                let base_vol = (self.settings.volume as f32 / 100.0).powi(2);
                let rem = (total_secs as f32 - self.elapsed_secs).max(0.0);
                let env = if self.elapsed_secs < fade {
                    (self.elapsed_secs / fade).clamp(0.05, 1.0)
                } else if rem < fade {
                    (rem / fade).clamp(0.05, 1.0)
                } else {
                    1.0
                };
                self.audio.set_volume(base_vol * env);
            }
            if self.elapsed_secs > 1.0 && !self.busy && self.audio.is_finished() {
                self.advance_or_refresh_radio(ctx);
            }
            ctx.request_repaint_after(Duration::from_millis(80));
        }

        if !self.show_settings {
            if let Some(rect) = ctx.input(|i| i.viewport().inner_rect) {
                let (w, h) = (rect.width(), rect.height());
                if (w - self.settings.window_width).abs() > 4.0
                    || (h - self.settings.window_height).abs() > 4.0
                {
                    self.settings.window_width = w;
                    self.settings.window_height = h;
                    self.settings.save();
                }
            }
        }

        let chassis_bg = apply_theme(ctx, &self.settings.theme);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(chassis_bg)
                    .inner_margin(egui::Margin::same(10.0)),
            )
            .show(ctx, |ui| {
                // Deck Title Bar
                egui::Frame::none()
                    .fill(PANEL_BG)
                    .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                    .inner_margin(egui::Margin::symmetric(8.0, 5.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("RIFFBOX")
                                    .font(FontId::new(13.0, FontFamily::Monospace))
                                    .strong()
                                    .color(RUST_ACCENT),
                            );
                            ui.label(
                                RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(Color32::GRAY),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if deck_btn(ui, "SETTINGS", self.show_settings)
                                        .on_hover_text("Настройки, прокси и О программе")
                                        .clicked()
                                    {
                                        self.show_settings = !self.show_settings;
                                        let target_w = if self.show_settings {
                                            1050.0
                                        } else {
                                            680.0
                                        };
                                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                                            Vec2::new(target_w, 740.0),
                                        ));
                                    }
                                    if !self.prefetch_cache.is_empty() {
                                        ui.label(
                                            RichText::new(format!(
                                                "CACHED:{}",
                                                self.prefetch_cache.len()
                                            ))
                                            .font(FontId::new(10.0, FontFamily::Monospace))
                                            .color(LCD_DIM),
                                        );
                                    }
                                    let badge = if self.busy {
                                        RichText::new("● BUSY").color(AMBER)
                                    } else if self.play_state == PlayState::Playing {
                                        RichText::new("▶ PLAYING").color(LCD_GREEN)
                                    } else {
                                        RichText::new("■ READY").color(LCD_DIM)
                                    };
                                    ui.label(badge.font(FontId::new(11.0, FontFamily::Monospace)));
                                },
                            );
                        });
                    });

                ui.add_space(6.0);

                // Main LCD + Waveform Deck
                let progress = if total_secs > 0 {
                    (self.elapsed_secs / total_secs as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let can_seek = total_secs > 0 && self.play_state != PlayState::Stopped;
                egui::Frame::none()
                    .fill(PANEL_BG)
                    .stroke(Stroke::new(1.0_f32, BORDER_DARK))
                    .inner_margin(egui::Margin::same(8.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                egui::Frame::none()
                                    .fill(LCD_BG)
                                    .stroke(Stroke::new(1.0_f32, BORDER_DARK))
                                    .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(format_mm_ss(self.elapsed_secs as u32))
                                                .font(FontId::new(26.0, FontFamily::Monospace))
                                                .strong()
                                                .color(LCD_GREEN),
                                        );
                                    });
                                ui.add_space(4.0);
                                if self.settings.spectrum_mode {
                                    if draw_live_spectrum(
                                        ui,
                                        &self.spectrum_slices,
                                        progress,
                                        self.play_state == PlayState::Playing,
                                    ) {
                                        self.settings.spectrum_mode = false;
                                        self.settings.save();
                                    }
                                } else if let Some(new_ratio) =
                                    draw_waveform(ui, &self.waveform, progress, can_seek)
                                {
                                    let new_secs = new_ratio * total_secs as f32;
                                    self.elapsed_secs = new_secs;
                                    self.audio.seek(new_secs);
                                }
                                let mode_lbl = if self.settings.spectrum_mode {
                                    "MODE: SPEC ⇄"
                                } else {
                                    "MODE: WAVE ⇄"
                                };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(mode_lbl)
                                                .font(FontId::new(9.5, FontFamily::Monospace))
                                                .color(LCD_DIM),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text("Переключить: реальная волна / 16-полосный спектр")
                                    .clicked()
                                {
                                    self.settings.spectrum_mode = !self.settings.spectrum_mode;
                                    self.settings.save();
                                }
                            });

                            ui.add_space(6.0);

                            ui.vertical(|ui| {
                                egui::Frame::none()
                                    .fill(LCD_BG)
                                    .stroke(Stroke::new(1.0_f32, BORDER_DARK))
                                    .inner_margin(egui::Margin::same(6.0))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            if let Some(tex) = &self.cover_texture {
                                                ui.image((tex.id(), Vec2::new(44.0, 44.0)));
                                            }
                                            let headline = match &current_track {
                                                Some(t) => format!("{} — {}", t.artist, t.title),
                                                None => "RIFFBOX AUDIO DECK".to_string(),
                                            };
                                            ui.vertical(|ui| {
                                                ui.label(
                                                    RichText::new(headline)
                                                        .font(FontId::new(
                                                            13.0,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .strong()
                                                        .color(LCD_GREEN),
                                                );
                                                ui.label(
                                                    RichText::new(&self.status_line)
                                                        .font(FontId::new(
                                                            10.5,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(LCD_DIM),
                                                );
                                            });
                                        });
                                    });

                                ui.add_space(6.0);

                                ui.horizontal(|ui| {
                                    let (kbps, codec, provider) = match &self.current_stream {
                                        Some(s) => (
                                            s.bitrate_kbps
                                                .map(|b| format!("{b} kbps"))
                                                .unwrap_or_else(|| "--- kbps".to_string()),
                                            s.codec
                                                .clone()
                                                .unwrap_or_else(|| "---".to_string())
                                                .to_uppercase(),
                                            s.provider.to_uppercase(),
                                        ),
                                        None => (
                                            "--- kbps".to_string(),
                                            "---".to_string(),
                                            "IDLE".to_string(),
                                        ),
                                    };

                                    for tag in [kbps, codec, provider] {
                                        egui::Frame::none()
                                            .fill(LCD_BG)
                                            .stroke(Stroke::new(1.0_f32, BORDER_DARK))
                                            .inner_margin(egui::Margin::symmetric(6.0, 2.0))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(tag)
                                                        .font(FontId::new(
                                                            11.0,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(AMBER),
                                                );
                                            });
                                    }
                                });
                            });
                        });

                        ui.add_space(6.0);

                        let progress = if total_secs > 0 {
                            (self.elapsed_secs / total_secs as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let can_seek = total_secs > 0 && self.play_state != PlayState::Stopped;
                        if let Some(new_ratio) = draw_seek_bar(ui, progress, can_seek) {
                            let new_secs = new_ratio * total_secs as f32;
                            self.elapsed_secs = new_secs;
                            self.audio.seek(new_secs);
                        }

                        ui.add_space(8.0);

                        // Transport Controls + Volume
                        ui.horizontal(|ui| {
                            if deck_btn(ui, "|<", false)
                                .on_hover_text("Предыдущий трек")
                                .clicked()
                            {
                                if let Some(idx) = self.current_index.or(self.selected) {
                                    if idx > 0 {
                                        self.play_index(idx - 1, ctx);
                                    }
                                }
                            }
                            if deck_btn(ui, "▶", self.play_state == PlayState::Playing)
                                .on_hover_text("Воспроизвести / Продолжить")
                                .clicked()
                            {
                                if self.play_state == PlayState::Paused {
                                    self.audio.resume();
                                    self.play_state = PlayState::Playing;
                                } else if let Some(idx) = self.selected.or(self.current_index) {
                                    self.play_index(idx, ctx);
                                }
                            }
                            if deck_btn(ui, "||", self.play_state == PlayState::Paused)
                                .on_hover_text("Пауза")
                                .clicked()
                                && self.play_state == PlayState::Playing
                            {
                                self.audio.pause();
                                self.play_state = PlayState::Paused;
                            }
                            if deck_btn(ui, "■", self.play_state == PlayState::Stopped)
                                .on_hover_text("Стоп")
                                .clicked()
                            {
                                self.audio.stop();
                                self.play_state = PlayState::Stopped;
                                self.elapsed_secs = 0.0;
                                self.status_line = "STOPPED".to_string();
                            }
                            if deck_btn(ui, ">|", false)
                                .on_hover_text("Следующий трек (без повторов)")
                                .clicked()
                            {
                                self.advance_or_refresh_radio(ctx);
                            }

                            ui.separator();

                            if deck_btn(ui, "SHUF", self.settings.shuffle)
                                .on_hover_text("Случайный порядок воспроизведения (Shuffle)")
                                .clicked()
                            {
                                self.settings.shuffle = !self.settings.shuffle;
                                self.settings.save();
                            }

                            if deck_btn(ui, "RADIO", false)
                                .on_hover_text("Подобрать похожие треки (Radio)")
                                .clicked()
                            {
                                self.spawn_radio(ctx);
                            }

                            if deck_btn(ui, "TOR", !self.torrent_results.is_empty())
                                .on_hover_text("Показать сохранённые торренты")
                                .clicked()
                            {
                                self.torrent_results.clear();
                                self.prefetch_cache.clear();
                                self.prefetching.clear();
                                self.played_indices.clear();
                                let saved = self.torrent_lib.all_tracks();
                                let count = saved.len();
                                self.playlist = saved;
                                self.selected = if count > 0 { Some(0) } else { None };
                                self.status_line = format!("SAVED TORRENTS ({count} TRACKS)");
                            }

                            if deck_btn(ui, "EQ", self.show_eq || self.settings.eq_enabled)
                                .on_hover_text("Открыть 10-полосный эквалайзер")
                                .clicked()
                            {
                                self.show_eq = !self.show_eq;
                            }

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let vol_resp = ui
                                        .add(
                                            egui::Slider::new(&mut self.settings.volume, 0..=100)
                                                .show_value(false)
                                                .trailing_fill(true),
                                        )
                                        .on_hover_text("Громкость");
                                    if vol_resp.changed() {
                                        let vol = (self.settings.volume as f32 / 100.0).powi(2);
                                        self.audio.set_volume(vol);
                                        self.settings.save();
                                    }
                                    ui.label(
                                        RichText::new(format!("VOL {}%", self.settings.volume))
                                            .font(FontId::new(11.0, FontFamily::Monospace))
                                            .color(Color32::LIGHT_GRAY),
                                    );
                                },
                            );
                        });

                        ui.add_space(4.0);

                        ui.horizontal(|ui| {
                            if deck_btn(ui, "LYR", self.show_lyrics)
                                .on_hover_text("Показать текст текущей песни (lrclib.net)")
                                .clicked()
                            {
                                self.show_lyrics = !self.show_lyrics;
                                if self.show_lyrics {
                                    if let Some(t) = self
                                        .current_index
                                        .and_then(|i| self.playlist.get(i))
                                        .cloned()
                                    {
                                        self.lyrics_text = "Загрузка текста...".to_string();
                                        let tx = self.tx.clone();
                                        let ctx_c = ctx.clone();
                                        let proxy_url = self.settings.proxy_url.clone();
                                        self.rt.spawn(async move {
                                            let proxy_opt = (!proxy_url.trim().is_empty())
                                                .then_some(proxy_url.as_str());
                                            let res = fetch_lyrics_payload(&t.artist, &t.title, proxy_opt)
                                                .await;
                                            let _ = tx.send(AppEvent::LyricsLoaded(res));
                                            ctx_c.request_repaint();
                                        });
                                    } else {
                                        self.lyrics_text = "Сначала включите трек.".to_string();
                                    }
                                }
                            }

                            if deck_btn(ui, "FAV", false)
                                .on_hover_text("Показать избранные треки")
                                .clicked()
                            {
                                self.torrent_results.clear();
                                self.prefetch_cache.clear();
                                self.prefetching.clear();
                                self.played_indices.clear();
                                let count = self.favorites.tracks.len();
                                self.playlist = self.favorites.tracks.clone();
                                self.selected = if count > 0 { Some(0) } else { None };
                                self.status_line = format!("FAVORITES ({count} TRACKS)");
                            }

                            if deck_btn(ui, "HIST", false)
                                .on_hover_text("История прослушиваний")
                                .clicked()
                            {
                                self.torrent_results.clear();
                                self.prefetch_cache.clear();
                                self.prefetching.clear();
                                self.played_indices.clear();
                                let count = self.history.tracks.len();
                                self.playlist = self.history.tracks.clone();
                                self.selected = if count > 0 { Some(0) } else { None };
                                self.status_line = format!("HISTORY ({count} TRACKS)");
                            }

                            if deck_btn(ui, "LIVE", false)
                                .on_hover_text("Онлайн-радиостанции (Radio Browser)")
                                .clicked()
                            {
                                let q = self.query.trim().to_string();
                                self.busy = true;
                                self.status_line = "LOADING LIVE RADIO STATIONS...".to_string();
                                let tx = self.tx.clone();
                                let ctx_c = ctx.clone();
                                let proxy_url = self.settings.proxy_url.clone();
                                self.rt.spawn(async move {
                                    let proxy_opt = (!proxy_url.trim().is_empty())
                                        .then_some(proxy_url.as_str());
                                    let res = search_radio_stations(&q, 20, proxy_opt)
                                        .await
                                        .map_err(|e| e.to_string());
                                    let _ = tx.send(AppEvent::TracksLoaded {
                                        label: "RADIO BROWSER".to_string(),
                                        tracks: res,
                                    });
                                    ctx_c.request_repaint();
                                });
                            }

                            if deck_btn(ui, "💾", self.current_audio_bytes.is_some())
                                .on_hover_text("Сохранить текущий трек в файл")
                                .clicked()
                            {
                                if let Some((bytes, ext)) = &self.current_audio_bytes {
                                    let suggested = current_track
                                        .as_ref()
                                        .map(|t| format!("{} - {}.{}", t.artist, t.title, ext))
                                        .unwrap_or_else(|| format!("track.{ext}"));
                                    if let Some(dest) = rfd::FileDialog::new()
                                        .set_file_name(&suggested)
                                        .save_file()
                                    {
                                        match std::fs::write(&dest, bytes) {
                                            Ok(()) => {
                                                self.status_line =
                                                    format!("SAVED: {}", dest.display());
                                            }
                                            Err(e) => {
                                                self.status_line = format!("SAVE ERROR: {e}");
                                            }
                                        }
                                    }
                                }
                            }
                        });

                        ui.add_space(6.0);

                        // Bitrate / Quality Selector + Full-Track yt-dlp installer
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("BITRATE")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(LCD_DIM),
                            );
                            for preset in QualityPreset::all() {
                                let tip = match preset {
                                    QualityPreset::Best => "Максимальное качество (FLAC / Best)",
                                    QualityPreset::High320 => "Высокое качество (до 320 kbps)",
                                    QualityPreset::Medium192 => "Среднее качество (до 192 kbps)",
                                    QualityPreset::Low128 => "Экономный трафик (до 128 kbps)",
                                };
                                if deck_btn(ui, preset.label(), self.settings.quality == *preset)
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    self.settings.quality = *preset;
                                    self.settings.save();
                                }
                            }
                            if !self.ytdlp_ready {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if deck_btn(ui, "GET YT-DLP", true)
                                            .on_hover_text("Скачать yt-dlp для полных треков")
                                            .clicked()
                                        {
                                            self.spawn_download_ytdlp(ctx);
                                        }
                                    },
                                );
                            }
                        });
                    });

                if self.show_eq {
                    ui.add_space(6.0);
                    egui::Frame::none()
                        .fill(PANEL_BG)
                        .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                        .inner_margin(egui::Margin::same(8.0))
                        .show(ui, |ui| {
                            let mut eq_changed = false;
                            ui.horizontal(|ui| {
                                eq_changed |= ui
                                    .checkbox(
                                        &mut self.settings.eq_enabled,
                                        RichText::new("EQ ON")
                                            .font(FontId::new(11.5, FontFamily::Monospace))
                                            .color(AMBER),
                                    )
                                    .on_hover_text("Включить/выключить 10-полосный эквалайзер")
                                    .changed();
                                ui.separator();
                                for (name, vals) in [
                                    ("FLAT", [0.0; 10]),
                                    ("ROCK", [5.0, 4.0, 2.5, 0.5, -1.0, -0.5, 1.5, 3.0, 4.5, 5.0]),
                                    ("BASS", [7.0, 6.0, 4.5, 2.5, 0.5, 0.0, -0.5, -0.5, 0.0, 0.5]),
                                    ("VOCAL", [-2.5, -1.5, 0.0, 1.5, 3.5, 4.5, 4.0, 2.5, 1.0, 0.0]),
                                    ("JAZZ", [3.5, 2.5, 1.0, 0.0, -1.5, -1.5, 0.5, 2.0, 3.0, 3.5]),
                                    ("CLUB", [4.5, 4.0, 2.0, 0.5, 0.0, 1.0, 2.5, 3.5, 4.0, 3.5]),
                                ] {
                                    if deck_btn(ui, name, false)
                                        .on_hover_text(format!("Пресет эквалайзера: {name}"))
                                        .clicked()
                                    {
                                        self.settings.eq_enabled = true;
                                        self.settings.eq_gains = vals;
                                        eq_changed = true;
                                    }
                                }
                            });
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                for (i, label) in EQ_LABELS.iter().enumerate() {
                                    ui.vertical(|ui| {
                                        ui.set_width(54.0);
                                        ui.label(
                                            RichText::new(format!(
                                                "{label}\n{:+.1}",
                                                self.settings.eq_gains[i]
                                            ))
                                            .font(FontId::new(9.5, FontFamily::Monospace))
                                            .color(LCD_DIM),
                                        );
                                        let resp = ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut self.settings.eq_gains[i],
                                                    -12.0..=12.0,
                                                )
                                                .vertical()
                                                .show_value(false),
                                            )
                                            .on_hover_text(format!("Усиление полосы {label} Hz (дБ)"));
                                        if resp.changed() {
                                            eq_changed = true;
                                        }
                                    });
                                }
                            });
                            if eq_changed {
                                self.audio
                                    .update_eq(self.settings.eq_enabled, self.settings.eq_gains);
                                self.settings.save();
                            }
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.eq_preset_name)
                                        .desired_width(130.0)
                                        .hint_text("Имя пресета..."),
                                );
                                if deck_btn(ui, "SAVE EQ", false)
                                    .on_hover_text("Сохранить текущий эквалайзер как пресет")
                                    .clicked()
                                {
                                    let name = self.eq_preset_name.trim().to_string();
                                    if !name.is_empty() {
                                        self.settings.custom_eq_presets.retain(|(n, _)| n != &name);
                                        self.settings
                                            .custom_eq_presets
                                            .push((name, self.settings.eq_gains));
                                        self.eq_preset_name.clear();
                                        self.settings.save();
                                    }
                                }
                                let mut remove_idx: Option<usize> = None;
                                for (i, (name, vals)) in
                                    self.settings.custom_eq_presets.clone().iter().enumerate()
                                {
                                    if deck_btn(ui, name, false)
                                        .on_hover_text("Применить пользовательский пресет")
                                        .clicked()
                                    {
                                        self.settings.eq_enabled = true;
                                        self.settings.eq_gains = *vals;
                                        self.audio.update_eq(true, *vals);
                                        self.settings.save();
                                    }
                                    if deck_btn(ui, "×", false)
                                        .on_hover_text("Удалить пресет")
                                        .clicked()
                                    {
                                        remove_idx = Some(i);
                                    }
                                }
                                if let Some(idx) = remove_idx {
                                    self.settings.custom_eq_presets.remove(idx);
                                    self.settings.save();
                                }
                            });
                        });
                }

                if self.show_lyrics {
                    ui.add_space(6.0);
                    egui::Frame::none()
                        .fill(LCD_BG)
                        .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                        .inner_margin(egui::Margin::same(8.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("LYRICS (LRCLIB.NET)")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .strong()
                                    .color(AMBER),
                            );
                            egui::ScrollArea::vertical()
                                .id_salt("lyrics_scroll")
                                .max_height(140.0)
                                .show(ui, |ui| {
                                    if !self.synced_lyrics.is_empty() {
                                        let active_idx = self
                                            .synced_lyrics
                                            .iter()
                                            .rposition(|l| l.time_secs <= self.elapsed_secs);
                                        for (i, line) in self.synced_lyrics.iter().enumerate() {
                                            let is_active = active_idx == Some(i);
                                            let color = if is_active { AMBER } else { LCD_DIM };
                                            let rt = RichText::new(&line.text)
                                                .font(FontId::new(11.5, FontFamily::Monospace))
                                                .color(color);
                                            let resp = ui.label(if is_active {
                                                rt.strong()
                                            } else {
                                                rt
                                            });
                                            if is_active && self.play_state == PlayState::Playing {
                                                resp.scroll_to_me(Some(egui::Align::Center));
                                            }
                                        }
                                    } else {
                                        ui.label(
                                            RichText::new(&self.lyrics_text)
                                                .font(FontId::new(11.5, FontFamily::Monospace))
                                                .color(LCD_GREEN),
                                        );
                                    }
                                });
                        });
                }

                ui.add_space(8.0);

                // Search Bar
                egui::Frame::none()
                    .fill(PANEL_BG)
                    .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                    .inner_margin(egui::Margin::same(6.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut self.query)
                                    .desired_width(ui.available_width() - 90.0)
                                    .font(FontId::new(13.0, FontFamily::Monospace))
                                    .hint_text("Search artist/track or paste magnet:?xt=..."),
                            );
                            let enter =
                                resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if enter
                                || deck_btn(ui, "SEARCH", self.busy)
                                    .on_hover_text("Найти треки или открыть magnet-ссылку")
                                    .clicked()
                            {
                                self.spawn_search(ctx);
                            }
                        });
                    });

                ui.add_space(6.0);

                // Playlist Editor
                egui::Frame::none()
                    .fill(LCD_BG)
                    .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                    .inner_margin(egui::Margin::same(6.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let header = if !self.torrent_results.is_empty() {
                                "TORRENT RELEASES (CLICK TO LOAD TRACKS)"
                            } else {
                                "PLAYLIST / DISCOVERY"
                            };
                            ui.label(
                                RichText::new(header)
                                    .font(FontId::new(11.5, FontFamily::Monospace))
                                    .strong()
                                    .color(AMBER),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let count_label = if !self.torrent_results.is_empty() {
                                        format!("{} TORRENTS", self.torrent_results.len())
                                    } else {
                                        format!("{} TRACKS", self.playlist.len())
                                    };
                                    ui.label(
                                        RichText::new(count_label)
                                            .font(FontId::new(11.0, FontFamily::Monospace))
                                            .color(LCD_DIM),
                                    );
                                    if deck_btn(ui, "M3U OUT", false)
                                        .on_hover_text("Экспортировать плейлист в .m3u")
                                        .clicked()
                                    {
                                        if let Some(path) = rfd::FileDialog::new()
                                            .add_filter("M3U Playlist", &["m3u", "m3u8"])
                                            .set_file_name("riffbox.m3u")
                                            .save_file()
                                        {
                                            match export_m3u(&path, &self.playlist) {
                                                Ok(()) => {
                                                    self.status_line =
                                                        format!("EXPORTED: {}", path.display());
                                                }
                                                Err(e) => {
                                                    self.status_line = format!("EXPORT ERROR: {e}");
                                                }
                                            }
                                        }
                                    }
                                    if deck_btn(ui, "M3U IN", false)
                                        .on_hover_text("Импортировать плейлист из .m3u")
                                        .clicked()
                                    {
                                        if let Some(path) = rfd::FileDialog::new()
                                            .add_filter("M3U Playlist", &["m3u", "m3u8"])
                                            .pick_file()
                                        {
                                            match import_m3u(&path) {
                                                Ok(tracks) => {
                                                    let count = tracks.len();
                                                    self.torrent_results.clear();
                                                    self.playlist = tracks;
                                                    self.selected =
                                                        if count > 0 { Some(0) } else { None };
                                                    self.status_line =
                                                        format!("IMPORTED M3U ({count} TRACKS)");
                                                }
                                                Err(e) => {
                                                    self.status_line = format!("IMPORT ERROR: {e}");
                                                }
                                            }
                                        }
                                    }
                                },
                            );
                        });
                        ui.separator();

                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if !self.torrent_results.is_empty() {
                                    let mut open_link: Option<String> = None;
                                    for (idx, item) in self.torrent_results.iter().enumerate() {
                                        let row = format!(
                                            "{:02}. [{} seeds | {}] {}",
                                            idx + 1,
                                            item.seeders,
                                            item.source,
                                            item.title
                                        );
                                        let resp = ui
                                            .add(egui::SelectableLabel::new(
                                                false,
                                                RichText::new(row)
                                                    .font(FontId::new(12.0, FontFamily::Monospace))
                                                    .color(AMBER),
                                            ))
                                            .on_hover_text(
                                                "Нажмите, чтобы загрузить список треков из этой раздачи",
                                            );
                                        if resp.clicked() {
                                            open_link = Some(item.link.clone());
                                        }
                                    }
                                    if let Some(link) = open_link {
                                        self.spawn_open_torrent(ctx, link);
                                    }
                                    return;
                                }

                                if self.playlist.is_empty() {
                                    ui.label(
                                        RichText::new(
                                            "Enter a query and press SEARCH, or press RADIO.",
                                        )
                                        .font(FontId::new(12.0, FontFamily::Monospace))
                                        .color(LCD_DIM),
                                    );
                                    return;
                                }

                                let mut clicked_play: Option<usize> = None;
                                let mut toggle_fav: Option<usize> = None;
                                for (idx, track) in self.playlist.iter().enumerate() {
                                    let is_selected = self.selected == Some(idx);
                                    let is_current = self.current_index == Some(idx);
                                    let is_fav = self.favorites.contains(track);
                                    let dur = track
                                        .duration_secs
                                        .map(format_mm_ss)
                                        .unwrap_or_else(|| "--:--".to_string());
                                    let cached_mark = if self.prefetch_cache.contains_key(&idx) {
                                        " *"
                                    } else {
                                        ""
                                    };
                                    let row_text = format!(
                                        "{:02}. {} - {}  [{}]{}",
                                        idx + 1,
                                        track.artist,
                                        track.title,
                                        dur,
                                        cached_mark
                                    );
                                    let color = if is_current {
                                        Color32::WHITE
                                    } else if is_selected {
                                        AMBER
                                    } else {
                                        LCD_GREEN
                                    };
                                    ui.horizontal(|ui| {
                                        let star = if is_fav { "★" } else { "☆" };
                                        let star_color = if is_fav { AMBER } else { LCD_DIM };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(star)
                                                        .font(FontId::new(
                                                            12.0,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(star_color),
                                                )
                                                .frame(false),
                                            )
                                            .on_hover_text("Добавить/убрать из избранного")
                                            .clicked()
                                        {
                                            toggle_fav = Some(idx);
                                        }
                                        let label = egui::SelectableLabel::new(
                                            is_selected,
                                            RichText::new(row_text)
                                                .font(FontId::new(12.0, FontFamily::Monospace))
                                                .color(color),
                                        );
                                        let resp = ui.add(label);
                                        if resp.clicked() {
                                            self.selected = Some(idx);
                                        }
                                        if resp.double_clicked() {
                                            clicked_play = Some(idx);
                                        }
                                    });
                                }

                                if let Some(idx) = toggle_fav {
                                    if let Some(t) = self.playlist.get(idx) {
                                        self.favorites.toggle(t);
                                    }
                                }
                                if let Some(idx) = clicked_play {
                                    self.play_index(idx, ctx);
                                }
                            });
                    });
            });
    }
}

async fn search_torrent_candidates(
    settings: &AppSettings,
    query: &str,
    proxy_opt: Option<&str>,
) -> Result<Vec<TorznabItem>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err("Empty torrent search query".to_string());
    }

    let mut items = Vec::new();
    let mut torznab_err = None;
    if !settings.rutracker_user.trim().is_empty() && !settings.rutracker_pass.trim().is_empty() {
        match TorrentProvider::search_rutracker(
            trimmed,
            &settings.rutracker_user,
            &settings.rutracker_pass,
            proxy_opt,
        )
        .await
        {
            Ok(found) => items.extend(found),
            Err(e) => torznab_err = Some(e.to_string()),
        }
    }
    if !settings.torznab_url.trim().is_empty() {
        match TorrentProvider::search_torznab(
            &settings.torznab_url,
            &settings.torznab_api_key,
            trimmed,
            proxy_opt,
        )
        .await
        {
            Ok(found) => items.extend(found),
            Err(e) => torznab_err = Some(e.to_string()),
        }
    }

    if items.is_empty() {
        items = TorrentProvider::search_public(trimmed, proxy_opt)
            .await
            .map_err(|e| match torznab_err {
                Some(te) => format!("RuTracker/Torznab: {te}; Public: {e}"),
                None => e.to_string(),
            })?;
    } else if let Ok(public) = TorrentProvider::search_public(trimmed, proxy_opt).await {
        items.extend(public);
    }

    Ok(items)
}

fn apply_theme(ctx: &egui::Context, theme_id: &str) -> Color32 {
    let (mut visuals, chassis, panel, extreme, widget_bg, accent, text) = match theme_id {
        "lcd" => (
            egui::Visuals::dark(),
            Color32::from_rgb(10, 24, 16),
            Color32::from_rgb(7, 18, 12),
            Color32::from_rgb(4, 12, 8),
            Color32::from_rgb(18, 42, 28),
            Color32::from_rgb(0, 255, 110),
            Color32::from_rgb(190, 255, 210),
        ),
        "amber" => (
            egui::Visuals::dark(),
            Color32::from_rgb(28, 20, 12),
            Color32::from_rgb(22, 14, 8),
            Color32::from_rgb(14, 9, 4),
            Color32::from_rgb(48, 34, 20),
            Color32::from_rgb(255, 176, 0),
            Color32::from_rgb(255, 224, 175),
        ),
        "light" => (
            egui::Visuals::light(),
            Color32::from_rgb(232, 235, 240),
            Color32::from_rgb(245, 247, 250),
            Color32::from_rgb(255, 255, 255),
            Color32::from_rgb(218, 222, 230),
            Color32::from_rgb(224, 90, 43),
            Color32::from_rgb(24, 28, 36),
        ),
        _ => (
            egui::Visuals::dark(),
            CHASSIS_BG,
            PANEL_BG,
            LCD_BG,
            Color32::from_rgb(44, 47, 58),
            AMBER,
            Color32::from_gray(235),
        ),
    };
    visuals.panel_fill = panel;
    visuals.window_fill = chassis;
    visuals.extreme_bg_color = extreme;
    visuals.override_text_color = Some(text);
    visuals.widgets.inactive.bg_fill = widget_bg;
    visuals.widgets.hovered.bg_fill = widget_bg.linear_multiply(1.15);
    visuals.widgets.active.bg_fill = accent;
    visuals.selection.bg_fill = accent.linear_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0_f32, accent);
    ctx.set_visuals(visuals);
    chassis
}

async fn fetch_lyrics_payload(
    artist: &str,
    title: &str,
    proxy_opt: Option<&str>,
) -> Result<(String, Vec<SyncedLine>), String> {
    let lr = fetch_lyrics(artist, title, proxy_opt)
        .await
        .map_err(|e| e.to_string())?;
    let synced = lr.synced.as_deref().map(parse_synced_lrc).unwrap_or_default();
    let plain = lr
        .plain
        .or_else(|| lr.synced.as_deref().map(strip_lrc_timestamps))
        .unwrap_or_else(|| "Текст не найден.".to_string());
    Ok((plain, synced))
}

async fn check_github_update(proxy_opt: Option<&str>) -> Result<Option<String>, String> {
    let mut builder = Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("RiffBox-Updater");
    if let Some(url) = proxy_opt.map(str::trim).filter(|s| !s.is_empty()) {
        let proxy = Proxy::all(url).map_err(|e| e.to_string())?;
        builder = builder.proxy(proxy);
    }
    let client = builder.build().map_err(|e| e.to_string())?;
    let resp = client
        .get("https://api.github.com/repos/pirotehnikng-cloud/RiffBox/releases/latest")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let json: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let current = format!("v{}", env!("CARGO_PKG_VERSION"));
    if !tag.is_empty() && tag != current {
        Ok(Some(tag.to_string()))
    } else {
        Ok(None)
    }
}

fn main() -> eframe::Result<()> {
    let saved = AppSettings::load();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/riffbox.png"))
        .expect("valid icon PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([
                saved.window_width.clamp(600.0, 1800.0),
                saved.window_height.clamp(600.0, 1200.0),
            ])
            .with_min_inner_size([600.0, 600.0])
            .with_icon(icon),
        ..Default::default()
    };

    eframe::run_native(
        "RiffBox",
        options,
        Box::new(|cc| Ok(Box::new(RiffBoxApp::new(cc)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_seconds_as_mm_ss() {
        assert_eq!(format_mm_ss(0), "00:00");
        assert_eq!(format_mm_ss(65), "01:05");
        assert_eq!(format_mm_ss(506), "08:26");
    }

    #[test]
    fn skips_empty_id3v2_header() {
        let mut buf = vec![0x49, 0x44, 0x33, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
        buf.extend_from_slice(&[0xFF, 0xFB, 0x92, 0x64]);
        assert_eq!(id3v2_offset(&buf), 10);
    }
}
