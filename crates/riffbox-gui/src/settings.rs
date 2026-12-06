use riffbox_core::QualityPreset;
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
    pub enable_local: bool,
    pub local_music_dir: String,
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
            enable_local: true,
            local_music_dir: default_music,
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
    let cache_dir = std::env::temp_dir().join("riffbox").join("cache");
    if let Ok(entries) = std::fs::read_dir(cache_dir) {
        for entry in entries.flatten() {
            if std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    removed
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
            enable_local: true,
            local_music_dir: String::new(),
        };
        let json = serde_json::to_string(&s).unwrap();
        let parsed: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.volume, 65);
        assert!(!parsed.enable_deezer);
        assert_eq!(parsed.quality, QualityPreset::High320);
    }
}
