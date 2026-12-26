use riffbox_core::{QualityPreset, Track};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub proxy_url: String,
    pub lastfm_api_key: String,
    pub volume: u8,
    pub quality: QualityPreset,
    pub shuffle: bool,
    pub enable_musicbrainz: bool,
    pub enable_deezer: bool,
    pub enable_ytdlp: bool,
    pub enable_soundcloud: bool,
    pub enable_audius: bool,
    pub enable_bandcamp: bool,
    pub enable_promodj: bool,
    pub enable_archive: bool,
    pub enable_torrent: bool,
    pub prefer_torrent: bool,
    pub enable_local: bool,
    pub local_music_dir: String,
    pub clear_cache_on_exit: bool,
    pub torznab_url: String,
    pub torznab_api_key: String,
    pub torrent_dir: String,
    pub rutracker_user: String,
    pub rutracker_pass: String,
    pub eq_enabled: bool,
    #[serde(deserialize_with = "deserialize_eq_gains")]
    pub eq_gains: [f32; 10],
    pub custom_eq_presets: Vec<(String, [f32; 10])>,
    pub normalize_volume: bool,
    pub crossfade_secs: f32,
    pub spectrum_mode: bool,
    pub theme: String,
    pub window_width: f32,
    pub window_height: f32,
}

fn deserialize_eq_gains<'de, D>(deserializer: D) -> Result<[f32; 10], D::Error>
where
    D: serde::Deserializer<'de>,
{
    let vec = Vec::<f32>::deserialize(deserializer)?;
    let mut out = [0.0; 10];
    for (dst, src) in out.iter_mut().zip(vec) {
        *dst = src.clamp(-12.0, 12.0);
    }
    Ok(out)
}

impl Default for AppSettings {
    fn default() -> Self {
        let default_proxy = std::env::var("HTTPS_PROXY")
            .or_else(|_| std::env::var("HTTP_PROXY"))
            .unwrap_or_default();
        let default_music = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(|h| {
                PathBuf::from(h)
                    .join("Music")
                    .to_string_lossy()
                    .into_owned()
            })
            .unwrap_or_default();

        Self {
            proxy_url: default_proxy,
            lastfm_api_key: std::env::var("LASTFM_API_KEY").unwrap_or_default(),
            volume: 80,
            quality: QualityPreset::Best,
            shuffle: false,
            enable_musicbrainz: true,
            enable_deezer: true,
            enable_ytdlp: true,
            enable_soundcloud: true,
            enable_audius: true,
            enable_bandcamp: true,
            enable_promodj: true,
            enable_archive: true,
            enable_torrent: true,
            prefer_torrent: false,
            enable_local: true,
            local_music_dir: default_music,
            clear_cache_on_exit: true,
            torznab_url: String::new(),
            torznab_api_key: String::new(),
            torrent_dir: String::new(),
            rutracker_user: String::new(),
            rutracker_pass: String::new(),
            eq_enabled: false,
            eq_gains: [0.0; 10],
            custom_eq_presets: Vec::new(),
            normalize_volume: true,
            crossfade_secs: 0.0,
            spectrum_mode: false,
            theme: "classic".to_string(),
            window_width: 680.0,
            window_height: 740.0,
        }
    }
}

fn settings_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("riffbox");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("settings.json")
}

impl AppSettings {
    pub fn load() -> Self {
        let path = settings_path();
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) {
        let path = settings_path();
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}

pub fn clear_audio_cache() -> usize {
    let mut removed = 0;
    let riff_dir = std::env::temp_dir().join("riffbox");
    let cache_dir = riff_dir.join("cache");
    if let Ok(entries) = std::fs::read_dir(&cache_dir) {
        for entry in entries.flatten() {
            if std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(&riff_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("playback_") && std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    let torrent_dir = std::env::temp_dir().join("riffbox_torrents");
    if torrent_dir.exists() && std::fs::remove_dir_all(&torrent_dir).is_ok() {
        removed += 1;
    }
    removed
}

pub fn trim_audio_cache(max_files: usize) {
    let cache_dir = std::env::temp_dir().join("riffbox").join("cache");
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let modified = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            Some((modified, e.path()))
        })
        .collect();

    if files.len() <= max_files {
        return;
    }
    files.sort_by_key(|(t, _)| *t);
    let to_remove = files.len() - max_files;
    for (_, path) in files.into_iter().take(to_remove) {
        let _ = std::fs::remove_file(path);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedTorrent {
    pub source: String,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TorrentLibrary {
    pub entries: Vec<SavedTorrent>,
}

fn torrents_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("riffbox");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("torrents.json")
}

impl TorrentLibrary {
    pub fn load() -> Self {
        let Ok(raw) = std::fs::read_to_string(torrents_path()) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(torrents_path(), json);
        }
    }

    pub fn upsert(&mut self, source: String, tracks: Vec<Track>) {
        if tracks.is_empty() {
            return;
        }
        if let Some(existing) = self.entries.iter_mut().find(|e| e.source == source) {
            existing.tracks = tracks;
        } else {
            self.entries.push(SavedTorrent { source, tracks });
        }
        self.save();
    }

    pub fn all_tracks(&self) -> Vec<Track> {
        self.entries
            .iter()
            .flat_map(|e| e.tracks.iter().cloned())
            .collect()
    }

    pub fn search(&self, query: &str) -> Vec<Track> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return self.all_tracks();
        }
        self.entries
            .iter()
            .flat_map(|e| e.tracks.iter())
            .filter(|t| {
                t.title.to_lowercase().contains(&needle)
                    || t.artist.to_lowercase().contains(&needle)
                    || t.album
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&needle)
            })
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_settings_json() {
        let s = AppSettings {
            proxy_url: "http://127.0.0.1:8080".to_string(),
            lastfm_api_key: String::new(),
            volume: 65,
            quality: QualityPreset::High320,
            shuffle: false,
            enable_musicbrainz: true,
            enable_deezer: false,
            enable_ytdlp: true,
            enable_soundcloud: true,
            enable_audius: true,
            enable_bandcamp: true,
            enable_promodj: true,
            enable_archive: true,
            enable_torrent: true,
            prefer_torrent: false,
            enable_local: true,
            local_music_dir: String::new(),
            clear_cache_on_exit: true,
            torznab_url: String::new(),
            torznab_api_key: String::new(),
            torrent_dir: String::new(),
            rutracker_user: String::new(),
            rutracker_pass: String::new(),
            eq_enabled: false,
            eq_gains: [0.0; 10],
            custom_eq_presets: Vec::new(),
            normalize_volume: true,
            crossfade_secs: 0.0,
            spectrum_mode: false,
            theme: "classic".to_string(),
            window_width: 680.0,
            window_height: 740.0,
        };
        let json = serde_json::to_string(&s).unwrap();
        let parsed: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.volume, 65);
        assert!(!parsed.enable_deezer);
        assert_eq!(parsed.quality, QualityPreset::High320);
    }
}
