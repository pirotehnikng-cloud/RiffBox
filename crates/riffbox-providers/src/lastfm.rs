use async_trait::async_trait;
use reqwest::{Client, Proxy};
use riffbox_core::{Recommender, RiffBoxError, Track};
use serde::Deserialize;
use std::time::Duration;

const LASTFM_API: &str = "https://ws.audioscrobbler.com/2.0/";

/// Recommendation engine backed by the Last.fm API (requires user-supplied API key).
pub struct LastFmRecommender {
    client: Client,
    api_key: String,
}

impl LastFmRecommender {
    pub fn new(api_key: impl Into<String>, proxy_url: Option<&str>) -> Result<Self, RiffBoxError> {
        let mut builder = Client::builder().timeout(Duration::from_secs(10));
        if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
            let proxy = Proxy::all(url).map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;
            builder = builder.proxy(proxy);
        }
        let client = builder
            .build()
            .map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;
        Ok(Self {
            client,
            api_key: api_key.into(),
        })
    }

    async fn similar_artists(
        &self,
        artist: &str,
        limit: usize,
    ) -> Result<Vec<String>, RiffBoxError> {
        let limit_str = limit.clamp(1, 20).to_string();
        let resp = self
            .client
            .get(LASTFM_API)
            .query(&[
                ("method", "artist.getsimilar"),
                ("artist", artist),
                ("api_key", self.api_key.as_str()),
                ("limit", &limit_str),
                ("format", "json"),
            ])
            .send()
            .await
            .map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(RiffBoxError::Recommendation(format!(
                "Last.fm HTTP {}",
                resp.status()
            )));
        }

        let body = resp
            .text()
            .await
            .map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;
        parse_similar_artists(&body)
    }

    async fn top_tracks(&self, artist: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError> {
        let limit_str = limit.clamp(1, 10).to_string();
        let resp = self
            .client
            .get(LASTFM_API)
            .query(&[
                ("method", "artist.gettoptracks"),
                ("artist", artist),
                ("api_key", self.api_key.as_str()),
                ("limit", &limit_str),
                ("format", "json"),
            ])
            .send()
            .await
            .map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;

        if !resp.status().is_success() {
            return Ok(Vec::new());
        }

        let body = resp
            .text()
            .await
            .map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;
        parse_top_tracks(&body)
    }
}

#[derive(Debug, Deserialize)]
struct LfmSimilarArtistsResp {
    similarartists: Option<LfmArtistsList>,
}

#[derive(Debug, Deserialize)]
struct LfmArtistsList {
    #[serde(default)]
    artist: Vec<LfmArtist>,
}

#[derive(Debug, Deserialize)]
struct LfmArtist {
    name: String,
}

#[derive(Debug, Deserialize)]
struct LfmTopTracksResp {
    toptracks: Option<LfmTracksList>,
}

#[derive(Debug, Deserialize)]
struct LfmTracksList {
    #[serde(default)]
    track: Vec<LfmTrack>,
}

#[derive(Debug, Deserialize)]
struct LfmTrack {
    name: String,
    mbid: Option<String>,
    artist: LfmArtist,
}

fn parse_similar_artists(json: &str) -> Result<Vec<String>, RiffBoxError> {
    let parsed: LfmSimilarArtistsResp =
        serde_json::from_str(json).map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;
    Ok(parsed
        .similarartists
        .map(|s| s.artist.into_iter().map(|a| a.name).collect())
        .unwrap_or_default())
}

fn parse_top_tracks(json: &str) -> Result<Vec<Track>, RiffBoxError> {
    let parsed: LfmTopTracksResp =
        serde_json::from_str(json).map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;
    Ok(parsed
        .toptracks
        .map(|list| {
            list.track
                .into_iter()
                .map(|t| Track {
                    mbid: t.mbid.filter(|s| !s.trim().is_empty()),
                    title: t.name,
                    artist: t.artist.name,
                    album: None,
                    duration_secs: None,
                })
                .collect()
        })
        .unwrap_or_default())
}

#[async_trait]
impl Recommender for LastFmRecommender {
    fn name(&self) -> &'static str {
        "lastfm"
    }

    async fn recommend(&self, seed: &[Track], limit: usize) -> Result<Vec<Track>, RiffBoxError> {
        if self.api_key.trim().is_empty() {
            return Err(RiffBoxError::Recommendation(
                "Last.fm API key is empty".to_string(),
            ));
        }
        let artist = seed
            .first()
            .map(|t| t.artist.trim())
            .filter(|a| !a.is_empty())
            .ok_or_else(|| {
                RiffBoxError::Recommendation("seed artist is required".to_string())
            })?;

        let similar = self.similar_artists(artist, 5).await?;
        let mut tracks = Vec::new();
        for sim_artist in similar {
            if tracks.len() >= limit {
                break;
            }
            if let Ok(mut top) = self.top_tracks(&sim_artist, 3).await {
                tracks.append(&mut top);
            }
        }
        tracks.truncate(limit);
        Ok(tracks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lastfm_similar_artists() {
        let sample = r#"{
            "similarartists": {
                "artist": [
                    { "name": "Кино" },
                    { "name": "ДДТ" }
                ]
            }
        }"#;
        let artists = parse_similar_artists(sample).unwrap();
        assert_eq!(artists, vec!["Кино", "ДДТ"]);
    }

    #[test]
    fn parses_lastfm_top_tracks() {
        let sample = r#"{
            "toptracks": {
                "track": [
                    {
                        "name": "Группа крови",
                        "mbid": "",
                        "artist": { "name": "Кино" }
                    }
                ]
            }
        }"#;
        let tracks = parse_top_tracks(sample).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].artist, "Кино");
        assert_eq!(tracks[0].title, "Группа крови");
        assert!(tracks[0].mbid.is_none());
    }
}
