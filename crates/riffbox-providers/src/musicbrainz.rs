use async_trait::async_trait;
use reqwest::{Client, Proxy};
use riffbox_core::{MetadataCatalog, RiffBoxError, Track};
use serde::Deserialize;
use std::error::Error as StdError;
use std::time::Duration;

const USER_AGENT: &str = "RiffBox/0.1.0 (https://github.com/pirotehnikng-cloud/RiffBox)";
const MUSICBRAINZ_API: &str = "https://musicbrainz.org/ws/2/recording";

/// Metadata catalog backed by the public MusicBrainz Web Service (v2).
pub struct MusicBrainzCatalog {
    client: Client,
}

impl MusicBrainzCatalog {
    pub fn new() -> Result<Self, RiffBoxError> {
        Self::with_proxy(None)
    }

    pub fn with_proxy(proxy_url: Option<&str>) -> Result<Self, RiffBoxError> {
        let mut builder = Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(7));
        if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
            let proxy = Proxy::all(url).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
            builder = builder.proxy(proxy);
        }
        let client = builder
            .build()
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        Ok(Self { client })
    }
}

#[derive(Debug, Deserialize)]
struct MbSearchResponse {
    #[serde(default)]
    recordings: Vec<MbRecording>,
}

#[derive(Debug, Deserialize)]
struct MbRecording {
    id: String,
    title: String,
    length: Option<u64>,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<MbArtistCredit>,
    #[serde(default)]
    releases: Vec<MbRelease>,
}

#[derive(Debug, Deserialize)]
struct MbArtistCredit {
    name: String,
}

#[derive(Debug, Deserialize)]
struct MbRelease {
    title: String,
}

fn parse_recordings(json: &str) -> Result<Vec<Track>, RiffBoxError> {
    let parsed: MbSearchResponse =
        serde_json::from_str(json).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    let tracks = parsed
        .recordings
        .into_iter()
        .map(|rec| {
            let artist = rec
                .artist_credit
                .first()
                .map(|a| a.name.clone())
                .unwrap_or_else(|| "Unknown Artist".to_string());
            let album = rec.releases.first().map(|r| r.title.clone());
            let duration_secs = rec.length.map(|ms| (ms / 1000) as u32);

            Track {
                mbid: Some(rec.id),
                title: rec.title,
                artist,
                album,
                duration_secs,
            }
        })
        .collect();

    Ok(tracks)
}

fn format_err_chain(err: &dyn StdError) -> String {
    let mut msg = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        msg.push_str(": ");
        msg.push_str(&cause.to_string());
        source = cause.source();
    }
    msg
}

#[async_trait]
impl MetadataCatalog for MusicBrainzCatalog {
    fn name(&self) -> &'static str {
        "musicbrainz"
    }

    async fn search_tracks(&self, query: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError> {
        let limit_str = limit.clamp(1, 25).to_string();
        let response = self
            .client
            .get(MUSICBRAINZ_API)
            .query(&[("query", query), ("limit", &limit_str), ("fmt", "json")])
            .send()
            .await
            .map_err(|e| RiffBoxError::Metadata(format_err_chain(&e)))?;

        if !response.status().is_success() {
            return Err(RiffBoxError::Metadata(format!(
                "MusicBrainz returned HTTP {}",
                response.status()
            )));
        }

        let body = response
            .text()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        parse_recordings(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_musicbrainz_recording_response() {
        let sample = r#"{
            "recordings": [
                {
                    "id": "b1a9c0e7-1234-5678-9abc-def012345678",
                    "title": "Money for Nothing",
                    "length": 506000,
                    "artist-credit": [{ "name": "Dire Straits" }],
                    "releases": [{ "title": "Brothers in Arms" }]
                }
            ]
        }"#;

        let tracks = parse_recordings(sample).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].artist, "Dire Straits");
        assert_eq!(tracks[0].title, "Money for Nothing");
        assert_eq!(tracks[0].album.as_deref(), Some("Brothers in Arms"));
        assert_eq!(tracks[0].duration_secs, Some(506));
        assert_eq!(
            tracks[0].mbid.as_deref(),
            Some("b1a9c0e7-1234-5678-9abc-def012345678")
        );
    }
}
