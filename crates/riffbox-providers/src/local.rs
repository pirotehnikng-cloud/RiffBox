use async_trait::async_trait;
use lofty::file::AudioFile;
use lofty::prelude::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::Accessor;
use riffbox_core::{
    AudioProvider, AudioStream, MetadataCatalog, QualityPreset, RiffBoxError, Track,
};
use std::path::{Path, PathBuf};

/// Local folder music library powered by `lofty` tag parsing.
pub struct LocalLibraryProvider {
    root: PathBuf,
}

impl LocalLibraryProvider {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn scan_matching(&self, query: &str, limit: usize) -> Vec<Track> {
        if !self.root.exists() {
            return Vec::new();
        }
        let needle = query.trim().to_lowercase();
        let mut results = Vec::new();
        collect_tracks(&self.root, &needle, limit, &mut results);
        results
    }
}

fn is_supported_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .is_some_and(|ext| matches!(ext.as_str(), "mp3" | "flac" | "m4a" | "ogg" | "wav" | "aac"))
}

fn read_track_meta(path: &Path) -> Track {
    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown Track")
        .to_string();

    let mut artist = "Local Library".to_string();
    let mut title = fallback_title;
    let mut album = None;
    let mut duration_secs = None;

    if let Ok(tagged) = Probe::open(path).and_then(|p| p.read()) {
        duration_secs = Some(tagged.properties().duration().as_secs() as u32);
        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            if let Some(a) = tag.artist() {
                if !a.trim().is_empty() {
                    artist = a.to_string();
                }
            }
            if let Some(t) = tag.title() {
                if !t.trim().is_empty() {
                    title = t.to_string();
                }
            }
            if let Some(alb) = tag.album() {
                if !alb.trim().is_empty() {
                    album = Some(alb.to_string());
                }
            }
        }
    }

    Track {
        mbid: Some(format!("local:{}", path.display())),
        title,
        artist,
        album,
        duration_secs,
    }
}

fn collect_tracks(dir: &Path, needle: &str, limit: usize, out: &mut Vec<Track>) {
    if out.len() >= limit {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= limit {
            break;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_tracks(&path, needle, limit, out);
        } else if is_supported_audio(&path) {
            let track = read_track_meta(&path);
            let hay = format!(
                "{} {} {}",
                track.artist,
                track.title,
                path.to_string_lossy()
            )
            .to_lowercase();
            if needle.is_empty() || hay.contains(needle) {
                out.push(track);
            }
        }
    }
}

#[async_trait]
impl MetadataCatalog for LocalLibraryProvider {
    fn name(&self) -> &'static str {
        "local"
    }

    async fn search_tracks(&self, query: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError> {
        Ok(self.scan_matching(query, limit))
    }
}

#[async_trait]
impl AudioProvider for LocalLibraryProvider {
    fn name(&self) -> &'static str {
        "local"
    }

    async fn resolve(&self, track: &Track) -> Result<Option<AudioStream>, RiffBoxError> {
        self.resolve_with_quality(track, QualityPreset::Best).await
    }

    async fn resolve_with_quality(
        &self,
        track: &Track,
        _quality: QualityPreset,
    ) -> Result<Option<AudioStream>, RiffBoxError> {
        if let Some(path) = track.mbid.as_deref().and_then(|s| s.strip_prefix("local:")) {
            let p = Path::new(path);
            if p.exists() {
                let codec = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_lowercase);
                return Ok(Some(AudioStream {
                    provider: "local".to_string(),
                    uri: format!("file://{path}"),
                    codec,
                    bitrate_kbps: None,
                }));
            }
        }

        let query = format!("{} {}", track.artist, track.title);
        let matches = self.scan_matching(&query, 1);
        let Some(hit) = matches.into_iter().next() else {
            return Ok(None);
        };
        let Some(path) = hit.mbid.as_deref().and_then(|s| s.strip_prefix("local:")) else {
            return Ok(None);
        };
        let codec = Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_lowercase);

        Ok(Some(AudioStream {
            provider: "local".to_string(),
            uri: format!("file://{path}"),
            codec,
            bitrate_kbps: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_audio_extensions() {
        assert!(is_supported_audio(Path::new("song.flac")));
        assert!(is_supported_audio(Path::new("SONG.MP3")));
        assert!(!is_supported_audio(Path::new("cover.jpg")));
    }
}
