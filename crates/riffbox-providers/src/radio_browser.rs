use reqwest::{Client, Proxy};
use riffbox_core::{RiffBoxError, Track};
use serde::Deserialize;
use std::time::Duration;

#[derive(Debug, Clone, Deserialize)]
pub struct RadioStation {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url_resolved: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub tags: String,
    #[serde(default)]
    pub bitrate: u32,
}

impl RadioStation {
    pub fn stream_url(&self) -> &str {
        if !self.url_resolved.trim().is_empty() {
            self.url_resolved.trim()
        } else {
            self.url.trim()
        }
    }
}

/// Queries the public Radio Browser API for live internet radio stations.
pub async fn search_radio_stations(
    query: &str,
    limit: usize,
    proxy_url: Option<&str>,
) -> Result<Vec<Track>, RiffBoxError> {
    let mut builder = Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("RiffBox/0.11 (https://github.com/pirotehnikng-cloud/RiffBox)");
    if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        let proxy = Proxy::all(url).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        builder = builder.proxy(proxy);
    }
    let client = builder
        .build()
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    let limit_str = limit.clamp(1, 50).to_string();
    let trimmed = query.trim();
    let mut params = vec![
        ("limit", limit_str.as_str()),
        ("hidebroken", "true"),
        ("order", "votes"),
        ("reverse", "true"),
    ];
    if !trimmed.is_empty() {
        params.push(("name", trimmed));
    }

    let resp = client
        .get("https://de1.api.radio-browser.info/json/stations/search")
        .query(&params)
        .send()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(RiffBoxError::Metadata(format!(
            "Radio Browser returned HTTP {}",
            resp.status()
        )));
    }

    let stations = resp
        .json::<Vec<RadioStation>>()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    Ok(stations_to_tracks(stations))
}

fn stations_to_tracks(stations: Vec<RadioStation>) -> Vec<Track> {
    stations
        .into_iter()
        .filter_map(|st| {
            let url = st.stream_url().to_string();
            if url.is_empty() || st.name.trim().is_empty() {
                return None;
            }
            let artist = if !st.country.trim().is_empty() {
                format!("RADIO • {}", st.country.trim())
            } else {
                "RADIO".to_string()
            };
            let album = if st.bitrate > 0 {
                Some(format!("{} kbps • {}", st.bitrate, st.tags.trim()))
            } else if !st.tags.trim().is_empty() {
                Some(st.tags.trim().to_string())
            } else {
                None
            };
            Some(Track {
                mbid: Some(format!("radio:{url}")),
                title: st.name.trim().to_string(),
                artist,
                album,
                duration_secs: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_radio_stations_to_tracks() {
        let tracks = stations_to_tracks(vec![RadioStation {
            name: "Jazz FM".to_string(),
            url_resolved: "https://example.com/jazz.mp3".to_string(),
            url: String::new(),
            country: "RU".to_string(),
            tags: "jazz,smooth".to_string(),
            bitrate: 192,
        }]);
        assert_eq!(tracks.len(), 1);
        assert_eq!(
            tracks[0].mbid.as_deref(),
            Some("radio:https://example.com/jazz.mp3")
        );
        assert_eq!(tracks[0].artist, "RADIO • RU");
    }
}
