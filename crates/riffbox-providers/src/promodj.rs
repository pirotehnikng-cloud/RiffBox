use crate::ytdlp::YtDlpProvider;
use async_trait::async_trait;
use reqwest::{Client, Proxy};
use riffbox_core::{
    AudioProvider, AudioStream, MetadataCatalog, QualityPreset, RiffBoxError, Track,
};
use std::time::Duration;

const PROMODJ_SEARCH_URL: &str = "https://promodj.com/search";

/// Russian electronic & DJ music catalog/provider backed by PromoDJ.
pub struct PromoDjProvider {
    client: Client,
    proxy_url: Option<String>,
}

impl PromoDjProvider {
    pub fn new(proxy_url: Option<&str>) -> Result<Self, RiffBoxError> {
        let mut builder = Client::builder()
            .user_agent("Mozilla/5.0 (compatible; RiffBox/0.10)")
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

    async fn find_track_pages(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<String>, RiffBoxError> {
        let resp = self
            .client
            .get(PROMODJ_SEARCH_URL)
            .query(&[("q", query), ("mode", "music")])
            .send()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(RiffBoxError::Metadata(format!(
                "PromoDJ returned HTTP {}",
                resp.status()
            )));
        }

        let html = resp
            .text()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        Ok(extract_promodj_track_urls(&html, limit))
    }
}

fn extract_promodj_track_urls(html: &str, limit: usize) -> Vec<String> {
    let mut urls = Vec::new();
    let mut rest = html;

    while let Some(pos) = rest.find("https://promodj.com/") {
        let slice = &rest[pos..];
        let end = slice
            .find(['"', '\'', '<', ' ', '\n', '\r'])
            .unwrap_or(slice.len());
        let clean = slice[..end].split('?').next().unwrap_or(&slice[..end]);

        if clean.contains("/tracks/") && !urls.iter().any(|u| u == clean) {
            urls.push(clean.to_string());
            if urls.len() >= limit {
                break;
            }
        }
        rest = &slice[end.max(1)..];
    }

    urls
}

fn extract_mp3_url(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(pos) = rest.find("https://") {
        let slice = &rest[pos..];
        let end = slice
            .find(['"', '\'', '<', ' ', '\n', '\r'])
            .unwrap_or(slice.len());
        let candidate = &slice[..end];
        if candidate.contains(".mp3") {
            return Some(candidate.to_string());
        }
        rest = &slice[end.max(1)..];
    }
    None
}

fn title_from_promodj_url(url: &str) -> (String, String) {
    let parts: Vec<&str> = url.split('/').collect();
    let artist = parts.get(3).copied().unwrap_or("PromoDJ").replace('_', " ");
    let title = parts.last().copied().unwrap_or("Track").replace('_', " ");
    (artist, title)
}

#[async_trait]
impl MetadataCatalog for PromoDjProvider {
    fn name(&self) -> &'static str {
        "promodj"
    }

    async fn search_tracks(&self, query: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError> {
        let urls = self.find_track_pages(query, limit).await?;
        Ok(urls
            .into_iter()
            .map(|url| {
                let (artist, title) = title_from_promodj_url(&url);
                Track {
                    mbid: Some(format!("promodj:{url}")),
                    title,
                    artist,
                    album: Some("PromoDJ".to_string()),
                    duration_secs: None,
                }
            })
            .collect())
    }
}

#[async_trait]
impl AudioProvider for PromoDjProvider {
    fn name(&self) -> &'static str {
        "promodj"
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
            .and_then(|s| s.strip_prefix("promodj:"))
        {
            u.to_string()
        } else {
            let query = format!("{} {}", track.artist, track.title);
            let Some(first) = self.find_track_pages(&query, 1).await?.into_iter().next() else {
                return Ok(None);
            };
            first
        };

        if let Ok(resp) = self.client.get(&url).send().await {
            if let Ok(html) = resp.text().await {
                if let Some(mp3) = extract_mp3_url(&html) {
                    return Ok(Some(AudioStream {
                        provider: "promodj".to_string(),
                        uri: mp3,
                        codec: Some("mp3".to_string()),
                        bitrate_kbps: Some(320),
                    }));
                }
            }
        }

        let ytdlp = YtDlpProvider::with_proxy(self.proxy_url.as_deref());
        ytdlp
            .download_page_url(&url, quality, "promodj", Some("mp3".to_string()), None)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_promodj_track_and_mp3_urls() {
        let html = r#"
            <a href="https://promodj.com/dj_test/tracks/12345/my_track">Track</a>
            <a href="https://cdn.promodj.com/audio/12345.mp3?token=abc">MP3</a>
        "#;
        let pages = extract_promodj_track_urls(html, 5);
        assert_eq!(
            pages,
            vec!["https://promodj.com/dj_test/tracks/12345/my_track"]
        );
        let mp3 = extract_mp3_url(html).unwrap();
        assert!(mp3.contains(".mp3"));
    }
}
