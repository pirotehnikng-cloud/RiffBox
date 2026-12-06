use async_trait::async_trait;
use reqwest::{Client, Proxy};
use riffbox_core::{
    AudioProvider, AudioStream, MetadataCatalog, QualityPreset, RiffBoxError, Track,
};
use serde::Deserialize;
use std::time::Duration;

const AUDIUS_SEARCH_API: &str = "https://api.audius.co/v1/tracks/search";

/// Open decentralized music catalog and 320 kbps MP3 streamer backed by Audius.
pub struct AudiusProvider {
    client: Client,
}

impl AudiusProvider {
    pub fn new(proxy_url: Option<&str>) -> Result<Self, RiffBoxError> {
        let mut builder = Client::builder().timeout(Duration::from_secs(10));
        if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
            let proxy = Proxy::all(url).map_err(|e| RiffBoxError::Provider(e.to_string()))?;
            builder = builder.proxy(proxy);
        }
        let client = builder
            .build()
            .map_err(|e| RiffBoxError::Provider(e.to_string()))?;
        Ok(Self { client })
    }

    async fn query_raw(&self, query: &str) -> Result<Vec<AudiusTrack>, RiffBoxError> {
        let resp = self
            .client
            .get(AUDIUS_SEARCH_API)
            .query(&[("query", query), ("app_name", "RiffBox")])
            .send()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(RiffBoxError::Metadata(format!(
                "Audius returned HTTP {}",
                resp.status()
            )));
        }

        let body = resp
            .text()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        parse_audius_tracks(&body)
    }
}

#[derive(Debug, Deserialize)]
struct AudiusSearchResponse {
    #[serde(default)]
    data: Vec<AudiusTrack>,
}

#[derive(Debug, Deserialize)]
struct AudiusTrack {
    id: String,
    title: String,
    duration: Option<u32>,
    #[serde(default)]
    is_streamable: bool,
    user: Option<AudiusUser>,
    stream: Option<AudiusStream>,
}

#[derive(Debug, Deserialize)]
struct AudiusUser {
    name: String,
}

#[derive(Debug, Deserialize)]
struct AudiusStream {
    url: Option<String>,
}

fn parse_audius_tracks(json: &str) -> Result<Vec<AudiusTrack>, RiffBoxError> {
    let parsed: AudiusSearchResponse =
        serde_json::from_str(json).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
    Ok(parsed.data)
}

#[async_trait]
impl MetadataCatalog for AudiusProvider {
    fn name(&self) -> &'static str {
        "audius"
    }

    async fn search_tracks(&self, query: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError> {
        let raw = self.query_raw(query).await?;
        Ok(raw
            .into_iter()
            .filter(|t| t.is_streamable)
            .take(limit)
            .map(|t| Track {
                mbid: Some(format!("audius:{}", t.id)),
                title: t.title,
                artist: t
                    .user
                    .map(|u| u.name)
                    .unwrap_or_else(|| "Audius Artist".to_string()),
                album: Some("Audius".to_string()),
                duration_secs: t.duration,
            })
            .collect())
    }
}

#[async_trait]
impl AudioProvider for AudiusProvider {
    fn name(&self) -> &'static str {
        "audius"
    }

    async fn resolve(&self, track: &Track) -> Result<Option<AudioStream>, RiffBoxError> {
        self.resolve_with_quality(track, QualityPreset::Best).await
    }

    async fn resolve_with_quality(
        &self,
        track: &Track,
        _quality: QualityPreset,
    ) -> Result<Option<AudioStream>, RiffBoxError> {
        if let Some(id) = track.mbid.as_deref().and_then(|s| s.strip_prefix("audius:")) {
            return Ok(Some(AudioStream {
                provider: "audius".to_string(),
                uri: format!("https://api.audius.co/v1/tracks/{id}/stream?app_name=RiffBox"),
                codec: Some("mp3".to_string()),
                bitrate_kbps: Some(320),
            }));
        }

        let query = format!("{} {}", track.artist, track.title);
        let hits = self.query_raw(&query).await?;
        let Some(hit) = hits.into_iter().find(|t| t.is_streamable) else {
            return Ok(None);
        };

        let uri = hit
            .stream
            .and_then(|s| s.url)
            .unwrap_or_else(|| {
                format!(
                    "https://api.audius.co/v1/tracks/{}/stream?app_name=RiffBox",
                    hit.id
                )
            });

        Ok(Some(AudioStream {
            provider: "audius".to_string(),
            uri,
            codec: Some("mp3".to_string()),
            bitrate_kbps: Some(320),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_audius_search_response() {
        let sample = r#"{
            "data": [
                {
                    "id": "RKpwWNz",
                    "title": "MID EVIL QUEEN",
                    "duration": 165,
                    "is_streamable": true,
                    "user": { "name": "kstko" },
                    "stream": { "url": "https://example.invalid/stream" }
                }
            ]
        }"#;
        let tracks = parse_audius_tracks(sample).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "RKpwWNz");
        assert_eq!(tracks[0].duration, Some(165));
    }
}
