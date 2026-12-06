use crate::ytdlp::YtDlpProvider;
use async_trait::async_trait;
use reqwest::{Client, Proxy};
use riffbox_core::{
    AudioProvider, AudioStream, MetadataCatalog, QualityPreset, RiffBoxError, Track,
};
use std::time::Duration;

const BANDCAMP_SEARCH_URL: &str = "https://bandcamp.com/search";

/// Indie music catalog and audio resolver backed by Bandcamp + `yt-dlp`.
pub struct BandcampProvider {
    client: Client,
    proxy_url: Option<String>,
}

impl BandcampProvider {
    pub fn new(proxy_url: Option<&str>) -> Result<Self, RiffBoxError> {
        let mut builder = Client::builder()
            .user_agent("Mozilla/5.0 (compatible; RiffBox/0.9)")
            .timeout(Duration::from_secs(10));
        if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
            let proxy = Proxy::all(url).map_err(|e| RiffBoxError::Provider(e.to_string()))?;
            builder = builder.proxy(proxy);
        }
        let client = builder
            .build()
            .map_err(|e| RiffBoxError::Provider(e.to_string()))?;
        Ok(Self {
            client,
            proxy_url: proxy_url
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        })
    }

    async fn find_track_urls(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<String>, RiffBoxError> {
        let resp = self
            .client
            .get(BANDCAMP_SEARCH_URL)
            .query(&[("q", query), ("item_type", "t")])
            .send()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(RiffBoxError::Metadata(format!(
                "Bandcamp returned HTTP {}",
                resp.status()
            )));
        }

        let html = resp
            .text()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        Ok(extract_track_urls(&html, limit))
    }
}

fn extract_track_urls(html: &str, limit: usize) -> Vec<String> {
    let mut urls = Vec::new();
    let mut rest = html;

    while let Some(pos) = rest.find("https://") {
        let slice = &rest[pos..];
        let end = slice
            .find(['"', '\'', '<', ' ', '\n', '\r'])
            .unwrap_or(slice.len());
        let candidate = &slice[..end];
        let clean = candidate.split('?').next().unwrap_or(candidate);

        if clean.contains(".bandcamp.com/track/") && !urls.iter().any(|u| u == clean) {
            urls.push(clean.to_string());
            if urls.len() >= limit {
                break;
            }
        }
        rest = &slice[end.max(1)..];
    }

    urls
}

fn title_from_bandcamp_url(url: &str) -> (String, String) {
    let artist = url
        .strip_prefix("https://")
        .and_then(|s| s.split(".bandcamp.com").next())
        .unwrap_or("Bandcamp")
        .replace('-', " ");
    let title = url.rsplit('/').next().unwrap_or("Track").replace('-', " ");
    (artist, title)
}

#[async_trait]
impl MetadataCatalog for BandcampProvider {
    fn name(&self) -> &'static str {
        "bandcamp"
    }

    async fn search_tracks(&self, query: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError> {
        let urls = self.find_track_urls(query, limit).await?;
        Ok(urls
            .into_iter()
            .map(|url| {
                let (artist, title) = title_from_bandcamp_url(&url);
                Track {
                    mbid: Some(format!("bandcamp:{url}")),
                    title,
                    artist,
                    album: Some("Bandcamp".to_string()),
                    duration_secs: None,
                }
            })
            .collect())
    }
}

#[async_trait]
impl AudioProvider for BandcampProvider {
    fn name(&self) -> &'static str {
        "bandcamp"
    }

    async fn resolve(&self, track: &Track) -> Result<Option<AudioStream>, RiffBoxError> {
        self.resolve_with_quality(track, QualityPreset::Best).await
    }

    async fn resolve_with_quality(
        &self,
        track: &Track,
        quality: QualityPreset,
    ) -> Result<Option<AudioStream>, RiffBoxError> {
        let url = if let Some(u) = track
            .mbid
            .as_deref()
            .and_then(|s| s.strip_prefix("bandcamp:"))
        {
            u.to_string()
        } else {
            let query = format!("{} {}", track.artist, track.title);
            let Some(first) = self.find_track_urls(&query, 1).await?.into_iter().next() else {
                return Ok(None);
            };
            first
        };

        let ytdlp = YtDlpProvider::with_proxy(self.proxy_url.as_deref());
        ytdlp
            .download_page_url(&url, quality, "bandcamp", Some("mp3".to_string()), None)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_unique_bandcamp_track_urls() {
        let html = r#"
            <a href="https://cool-band.bandcamp.com/track/my-song?from=search">My Song</a>
            <a href="https://cool-band.bandcamp.com/track/my-song?from=search">Dup</a>
            <a href="https://other.bandcamp.com/album/ignore">Album</a>
        "#;
        let urls = extract_track_urls(html, 5);
        assert_eq!(urls, vec!["https://cool-band.bandcamp.com/track/my-song"]);
    }
}
