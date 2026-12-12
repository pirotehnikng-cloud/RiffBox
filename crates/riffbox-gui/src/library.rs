use riffbox_core::Track;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn config_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("riffbox");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn track_key(t: &Track) -> String {
    format!(
        "{}|{}",
        t.artist.trim().to_lowercase(),
        t.title.trim().to_lowercase()
    )
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FavoritesStore {
    #[serde(default)]
    pub tracks: Vec<Track>,
}

impl FavoritesStore {
    pub fn load() -> Self {
        let path = config_dir().join("favorites.json");
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = config_dir().join("favorites.json");
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }

    pub fn contains(&self, track: &Track) -> bool {
        let key = track_key(track);
        self.tracks.iter().any(|t| track_key(t) == key)
    }

    /// Toggles track membership and returns `true` if the track is now favorited.
    pub fn toggle(&mut self, track: &Track) -> bool {
        let key = track_key(track);
        if let Some(pos) = self.tracks.iter().position(|t| track_key(t) == key) {
            self.tracks.remove(pos);
            self.save();
            false
        } else {
            self.tracks.insert(0, track.clone());
            self.save();
            true
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HistoryStore {
    #[serde(default)]
    pub tracks: Vec<Track>,
}

impl HistoryStore {
    pub fn load() -> Self {
        let path = config_dir().join("history.json");
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = config_dir().join("history.json");
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }

    pub fn record(&mut self, track: &Track) {
        let key = track_key(track);
        self.tracks.retain(|t| track_key(t) != key);
        self.tracks.insert(0, track.clone());
        self.tracks.truncate(100);
        self.save();
    }
}

pub fn export_m3u(path: &Path, tracks: &[Track]) -> Result<(), String> {
    let mut out = String::from("#EXTM3U\n");
    for t in tracks {
        let dur = t.duration_secs.map(|d| d as i64).unwrap_or(-1);
        out.push_str(&format!("#EXTINF:{dur},{} - {}\n", t.artist, t.title));
        let target = t
            .mbid
            .as_deref()
            .unwrap_or_else(|| t.title.as_str());
        out.push_str(target);
        out.push('\n');
    }
    std::fs::write(path, out).map_err(|e| e.to_string())
}

pub fn import_m3u(path: &Path) -> Result<Vec<Track>, String> {
    let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut tracks = Vec::new();
    let mut pending_meta: Option<(Option<u32>, String, String)> = None;

    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("#EXTM3U") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let (dur_str, label) = rest.split_once(',').unwrap_or(("-1", rest));
            let dur = dur_str
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|&d| d > 0)
                .map(|d| d as u32);
            let (artist, title) = label
                .split_once(" - ")
                .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
                .unwrap_or_else(|| ("Playlist".to_string(), label.trim().to_string()));
            pending_meta = Some((dur, artist, title));
        } else if !line.starts_with('#') {
            let (duration_secs, artist, title) = pending_meta.take().unwrap_or_else(|| {
                let stem = Path::new(line)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(line);
                ("Playlist".to_string(), stem.to_string())
                    .into_track_tuple()
            });
            let mbid = if line.starts_with("local:")
                || line.starts_with("torrent:")
                || line.starts_with("audius:")
                || line.starts_with("bandcamp:")
                || line.starts_with("promodj:")
                || line.starts_with("archive:")
                || line.starts_with("radio:")
            {
                Some(line.to_string())
            } else if Path::new(line).is_file() {
                Some(format!("local:{line}"))
            } else {
                None
            };
            tracks.push(Track {
                mbid,
                title,
                artist,
                album: None,
                duration_secs,
            });
        }
    }
    Ok(tracks)
}

trait IntoTrackTuple {
    fn into_track_tuple(self) -> (Option<u32>, String, String);
}

impl IntoTrackTuple for (String, String) {
    fn into_track_tuple(self) -> (Option<u32>, String, String) {
        (None, self.0, self.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_m3u_playlist() {
        let dir = std::env::temp_dir().join("riffbox_m3u_test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("test.m3u");
        let tracks = vec![Track {
            mbid: Some("audius:123".to_string()),
            title: "Track One".to_string(),
            artist: "Artist A".to_string(),
            album: None,
            duration_secs: Some(180),
        }];
        export_m3u(&path, &tracks).unwrap();
        let loaded = import_m3u(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].artist, "Artist A");
        assert_eq!(loaded[0].title, "Track One");
        assert_eq!(loaded[0].duration_secs, Some(180));
        assert_eq!(loaded[0].mbid.as_deref(), Some("audius:123"));
    }
}
