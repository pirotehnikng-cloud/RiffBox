use async_trait::async_trait;
use reqwest::{Client, Proxy};
use riffbox_core::{Recommender, RiffBoxError, Track};
use serde::Deserialize;
use std::error::Error as StdError;
use std::time::Duration;

const USER_AGENT: &str = "RiffBox/0.1.0 (https://github.com/pirotehnikng-cloud/RiffBox)";
const LB_RADIO_API: &str = "https://api.listenbrainz.org/1/explore/lb-radio";

/// Recommendation engine backed by ListenBrainz public LB Radio API.
pub struct ListenBrainzRecommender {
    client: Client,
    mode: String,
}

impl ListenBrainzRecommender {
    pub fn new() -> Result<Self, RiffBoxError> {
        Self::with_proxy(None)
    }

    pub fn with_proxy(proxy_url: Option<&str>) -> Result<Self, RiffBoxError> {
        let mut builder = Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(7));
        if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
            let proxy = Proxy::all(url).map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;
            builder = builder.proxy(proxy);
        }
        let client = builder
            .build()
            .map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;
        Ok(Self {
            client,
            mode: "medium".to_string(),
        })
    }
}

#[derive(Debug, Deserialize)]
struct LbRadioResponse {
    payload: LbPayload,
}

#[derive(Debug, Deserialize)]
struct LbPayload {
    #[serde(default)]
    jspf: LbJspf,
}

#[derive(Debug, Default, Deserialize)]
struct LbJspf {
    #[serde(default)]
    playlist: LbPlaylist,
}

#[derive(Debug, Default, Deserialize)]
struct LbPlaylist {
    #[serde(default)]
    track: Vec<LbTrack>,
}

#[derive(Debug, Deserialize)]
struct LbTrack {
    title: String,
    creator: String,
    album: Option<String>,
    duration: Option<u64>,
    identifier: Option<Vec<String>>,
}

fn parse_lb_radio(json: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError> {
    let parsed: LbRadioResponse =
        serde_json::from_str(json).map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;

    let tracks = parsed
        .payload
        .jspf
        .playlist
        .track
        .into_iter()
        .take(limit)
        .map(|t| {
            let mbid = t
                .identifier
                .and_then(|ids| ids.into_iter().next())
                .and_then(|url| url.rsplit('/').next().map(str::to_string));

            Track {
                mbid,
                title: t.title,
                artist: t.creator,
                album: t.album,
                duration_secs: t.duration.map(|ms| (ms / 1000) as u32),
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
impl Recommender for ListenBrainzRecommender {
    fn name(&self) -> &'static str {
        "listenbrainz"
    }

    async fn recommend(&self, seed: &[Track], limit: usize) -> Result<Vec<Track>, RiffBoxError> {
        let seed_artists: Vec<String> = seed
            .iter()
            .map(|t| format!("artist:({})", t.artist))
            .collect();

        if seed_artists.is_empty() {
            return Err(RiffBoxError::Recommendation(
                "at least one seed track or artist is required".to_string(),
            ));
        }

        let prompt = seed_artists.join(" ");
        let response = self
            .client
            .get(LB_RADIO_API)
            .query(&[("prompt", prompt.as_str()), ("mode", self.mode.as_str())])
            .send()
            .await
            .map_err(|e| RiffBoxError::Recommendation(format_err_chain(&e)))?;

        if !response.status().is_success() {
            return Err(RiffBoxError::Recommendation(format!(
                "ListenBrainz returned HTTP {}",
                response.status()
            )));
        }

        let body = response
            .text()
            .await
            .map_err(|e| RiffBoxError::Recommendation(e.to_string()))?;
        parse_lb_radio(&body, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listenbrainz_radio_payload() {
        let sample = r#"{
            "payload": {
                "jspf": {
                    "playlist": {
                        "track": [
                            {
                                "title": "Sultans of Swing",
                                "creator": "Dire Straits",
                                "album": "Dire Straits",
                                "duration": 348000,
                                "identifier": ["https://musicbrainz.org/recording/abc-123"]
                            }
                        ]
                    }
                }
            }
        }"#;

        let tracks = parse_lb_radio(sample, 10).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Sultans of Swing");
        assert_eq!(tracks[0].artist, "Dire Straits");
        assert_eq!(tracks[0].mbid.as_deref(), Some("abc-123"));
        assert_eq!(tracks[0].duration_secs, Some(348));
    }
}
