use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Core error type for RiffBox operations.
#[derive(Debug, Error)]
pub enum RiffBoxError {
    #[error("metadata lookup failed: {0}")]
    Metadata(String),

    #[error("no audio stream found for track: {0}")]
    StreamNotFound(String),

    #[error("provider error: {0}")]
    Provider(String),
}

/// Canonical track metadata normalized across catalog sources (MusicBrainz, Discogs, local tags).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Track {
    pub mbid: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_secs: Option<u32>,
}

/// Resolved audio stream returned by a provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioStream {
    pub provider: String,
    pub uri: String,
    pub codec: Option<String>,
    pub bitrate_kbps: Option<u32>,
}

/// Trait implemented by replaceable audio source backends (yt-dlp, librqbit, SoundCloud, local files).
#[async_trait]
pub trait AudioProvider: Send + Sync {
    fn name(&self) -> &'static str;
    async fn resolve(&self, track: &Track) -> Result<Option<AudioStream>, RiffBoxError>;
}

/// Trait implemented by recommendation engines (ListenBrainz, Last.fm, local ML ranker).
#[async_trait]
pub trait Recommender: Send + Sync {
    fn name(&self) -> &'static str;
    async fn recommend(&self, seed: &[Track], limit: usize) -> Result<Vec<Track>, RiffBoxError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_construction() {
        let track = Track {
            mbid: None,
            title: "Test Track".to_string(),
            artist: "Test Artist".to_string(),
            album: Some("Test Album".to_string()),
            duration_secs: Some(210),
        };
        assert_eq!(track.artist, "Test Artist");
        assert_eq!(track.duration_secs, Some(210));
    }
}
