use async_trait::async_trait;
use reqwest::{Client, Proxy};
use riffbox_core::{AudioProvider, AudioStream, MetadataCatalog, Recommender, RiffBoxError, Track};
use serde::Deserialize;
use std::error::Error as StdError;
use std::time::Duration;

const DEEZER_API: &str = "https://api.deezer.com";

/// Public Deezer API client used as a metadata catalog and artist-radio recommender.
pub struct DeezerProvider {
    client: Client,
}

impl DeezerProvider {
    pub fn new(proxy_url: Option<&str>) -> Result<Self, RiffBoxError> {
        let mut builder = Client::builder().timeout(Duration::from_secs(12));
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
struct DeezerTrackList {
    #[serde(default)]
    data: Vec<DeezerTrack>,
}

#[derive(Debug, Deserialize)]
struct DeezerTrack {
    id: u64,
    title: String,
    duration: Option<u32>,
    preview: Option<String>,
    artist: DeezerArtist,
    album: Option<DeezerAlbum>,
}

#[derive(Debug, Deserialize)]
struct DeezerArtist {
    name: String,
}

#[derive(Debug, Deserialize)]
struct DeezerAlbum {
    title: String,
}

#[derive(Debug, Deserialize)]
struct DeezerArtistSearch {
    #[serde(default)]
    data: Vec<DeezerArtistHit>,
}

#[derive(Debug, Deserialize)]
struct DeezerArtistHit {
    id: u64,
}

fn parse_tracks(json: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError> {
    let parsed: DeezerTrackList =
        serde_json::from_str(json).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    Ok(parsed
        .data
        .into_iter()
        .take(limit)
        .map(|t| Track {
            mbid: Some(format!("deezer:{}", t.id)),
            title: t.title,
            artist: t.artist.name,
            album: t.album.map(|a| a.title),
            duration_secs: t.duration,
        })
        .collect())
}

#[async_trait]
impl MetadataCatalog for DeezerProvider {
    fn name(&self) -> &'static str {
        "deezer"
    }

    async fn search_tracks(&self, query: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError> {
        let limit_str = limit.clamp(1, 25).to_string();
        let response = self
            .client
            .get(format!("{DEEZER_API}/search"))
            .query(&[("q", query), ("limit", &limit_str)])
            .send()
            .await
            .map_err(|e| RiffBoxError::Metadata(format_err_chain(&e)))?;

        if !response.status().is_success() {
            return Err(RiffBoxError::Metadata(format!(
                "Deezer returned HTTP {}",
                response.status()
            )));
        }

        let body = response
            .text()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        parse_tracks(&body, limit)
    }
}

#[async_trait]
impl Recommender for DeezerProvider {
    fn name(&self) -> &'static str {
        "deezer-radio"
    }

    async fn recommend(&self, seed: &[Track], limit: usize) -> Result<Vec<Track>, RiffBoxError> {
        let artist_name = seed
            .first()
            .map(|t| t.artist.trim())
            .filter(|a| !a.is_empty())
            .ok_or_else(|| {
                RiffBoxError::Recommendation("seed artist name is required".to_string())
            })?;

        let search_resp = self
            .client
            .get(format!("{DEEZER_API}/search/artist"))
            .query(&[("q", artist_name), ("limit", "1")])
            .send()
            .await
            .map_err(|e| RiffBoxError::Recommendation(format_err_chain(&e)))?;

        let search_body = search_resp
            .text()
            .await
            .map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;
        let artists: DeezerArtistSearch = serde_json::from_str(&search_body)
            .map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;

        let Some(artist) = artists.data.into_iter().next() else {
            return Ok(Vec::new());
        };

        let radio_resp = self
            .client
            .get(format!("{DEEZER_API}/artist/{}/radio", artist.id))
            .send()
            .await
            .map_err(|e| RiffBoxError::Recommendation(format_err_chain(&e)))?;

        if !radio_resp.status().is_success() {
            return Err(RiffBoxError::Recommendation(format!(
                "Deezer radio returned HTTP {}",
                radio_resp.status()
            )));
        }

        let radio_body = radio_resp
            .text()
            .await
            .map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;
        parse_tracks(&radio_body, limit)
    }
}

#[async_trait]
impl AudioProvider for DeezerProvider {
    fn name(&self) -> &'static str {
        "deezer-preview"
    }

    async fn resolve(&self, track: &Track) -> Result<Option<AudioStream>, RiffBoxError> {
        let query = format!("{} {}", track.artist, track.title);
        let response = self
            .client
            .get(format!("{DEEZER_API}/search"))
            .query(&[("q", query.as_str()), ("limit", "3")])
            .send()
            .await
            .map_err(|e| RiffBoxError::Provider(format_err_chain(&e)))?;

        if !response.status().is_success() {
            return Ok(None);
        }

        let body = response
            .text()
            .await
            .map_err(|e| RiffBoxError::Provider(e.to_string()))?;
        let parsed: DeezerTrackList =
            serde_json::from_str(&body).map_err(|e| RiffBoxError::Provider(e.to_string()))?;

        let stream = parsed
            .data
            .into_iter()
            .filter_map(|t| t.preview)
            .find(|url| !url.trim().is_empty())
            .map(|uri| AudioStream {
                provider: "deezer-preview".to_string(),
                uri,
                codec: Some("mp3".to_string()),
                bitrate_kbps: Some(128),
            });

        Ok(stream)
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_deezer_search_response() {
        let sample = r#"{
            "data": [
                {
                    "id": 12345,
                    "title": "Bohemian Rhapsody",
                    "duration": 354,
                    "artist": { "name": "Queen" },
                    "album": { "title": "A Night at the Opera" }
                }
            ]
        }"#;

        let tracks = parse_tracks(sample, 10).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].artist, "Queen");
        assert_eq!(tracks[0].title, "Bohemian Rhapsody");
        assert_eq!(tracks[0].duration_secs, Some(354));
    }
}
