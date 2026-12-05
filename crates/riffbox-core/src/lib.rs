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

    #[error("recommendation lookup failed: {0}")]
    Recommendation(String),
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
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudioStream {
    pub provider: String,
    pub uri: String,
    pub codec: Option<String>,
    pub bitrate_kbps: Option<u32>,
}

/// Trait implemented by metadata catalog backends (MusicBrainz, Discogs, local library).
#[async_trait]
pub trait MetadataCatalog: Send + Sync {
    fn name(&self) -> &'static str;
    async fn search_tracks(&self, query: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError>;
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

/// Resolves a track by trying registered audio providers in priority order.
pub struct ProviderChain {
    providers: Vec<Box<dyn AudioProvider>>,
}

impl ProviderChain {
    pub fn new(providers: Vec<Box<dyn AudioProvider>>) -> Self {
        Self { providers }
    }

    pub async fn resolve(&self, track: &Track) -> Result<AudioStream, RiffBoxError> {
        let mut last_err: Option<RiffBoxError> = None;

        for provider in &self.providers {
            match provider.resolve(track).await {
                Ok(Some(stream)) => return Ok(stream),
                Ok(None) => continue,
                Err(err) => last_err = Some(err),
            }
        }

        match last_err {
            Some(err) => Err(err),
            None => Err(RiffBoxError::StreamNotFound(format!(
                "{} - {}",
                track.artist, track.title
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct EmptyProvider;
    #[async_trait]
    impl AudioProvider for EmptyProvider {
        fn name(&self) -> &'static str {
            "empty"
        }
        async fn resolve(&self, _track: &Track) -> Result<Option<AudioStream>, RiffBoxError> {
            Ok(None)
        }
    }

    struct StubProvider;
    #[async_trait]
    impl AudioProvider for StubProvider {
        fn name(&self) -> &'static str {
            "stub"
        }
        async fn resolve(&self, track: &Track) -> Result<Option<AudioStream>, RiffBoxError> {
            Ok(Some(AudioStream {
                provider: self.name().to_string(),
                uri: format!("https://example.invalid/{}", track.title),
                codec: Some("opus".to_string()),
                bitrate_kbps: Some(160),
            }))
        }
    }

    fn sample_track() -> Track {
        Track {
            mbid: None,
            title: "Test Track".to_string(),
            artist: "Test Artist".to_string(),
            album: Some("Test Album".to_string()),
            duration_secs: Some(210),
        }
    }

    #[test]
    fn track_construction() {
        let track = sample_track();
        assert_eq!(track.artist, "Test Artist");
        assert_eq!(track.duration_secs, Some(210));
    }

    #[tokio::test]
    async fn provider_chain_falls_back_to_second_provider() {
        let chain = ProviderChain::new(vec![Box::new(EmptyProvider), Box::new(StubProvider)]);
        let stream = chain.resolve(&sample_track()).await.unwrap();
        assert_eq!(stream.provider, "stub");
        assert_eq!(stream.codec.as_deref(), Some("opus"));
    }

    #[tokio::test]
    async fn provider_chain_returns_not_found_when_all_return_none() {
        let chain = ProviderChain::new(vec![Box::new(EmptyProvider)]);
        let err = chain.resolve(&sample_track()).await.unwrap_err();
        assert!(matches!(err, RiffBoxError::StreamNotFound(_)));
    }
}
