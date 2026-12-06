use async_trait::async_trait;
use reqwest::{Client, Proxy};
use riffbox_core::{
    AudioProvider, AudioStream, MetadataCatalog, QualityPreset, RiffBoxError, Track,
};
use serde::Deserialize;
use std::time::Duration;

const ARCHIVE_SEARCH_API: &str = "https://archive.org/advancedsearch.php";
const ARCHIVE_META_API: &str = "https://archive.org/metadata";

/// Open-catalog metadata and audio provider backed by Internet Archive (`archive.org`).
pub struct ArchiveProvider {
    client: Client,
}

impl ArchiveProvider {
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
}

#[derive(Debug, Deserialize)]
struct ArchiveSearchResponse {
    response: ArchiveDocs,
}

#[derive(Debug, Deserialize)]
struct ArchiveDocs {
    #[serde(default)]
    docs: Vec<ArchiveDoc>,
}

#[derive(Debug, Deserialize)]
struct ArchiveDoc {
    identifier: String,
    title: Option<String>,
    creator: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ArchiveFilesResponse {
    #[serde(default)]
    result: Vec<ArchiveFile>,
}

#[derive(Debug, Deserialize)]
struct ArchiveFile {
    name: String,
    format: Option<String>,
}

fn parse_archive_docs(json: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError> {
    let parsed: ArchiveSearchResponse =
        serde_json::from_str(json).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    Ok(parsed
        .response
        .docs
        .into_iter()
        .take(limit)
        .map(|doc| Track {
            mbid: Some(format!("archive:{}", doc.identifier)),
            title: doc.title.unwrap_or_else(|| doc.identifier.clone()),
            artist: doc
                .creator
                .unwrap_or_else(|| "Internet Archive".to_string()),
            album: Some("Internet Archive".to_string()),
            duration_secs: None,
        })
        .collect())
}

fn pick_best_audio_file(files: &[ArchiveFile], quality: QualityPreset) -> Option<(&str, &str)> {
    let prefer_lossless = matches!(quality, QualityPreset::Best);
    let order: &[&str] = if prefer_lossless {
        &[".flac", ".mp3", ".ogg", ".m4a"]
    } else {
        &[".mp3", ".ogg", ".m4a", ".flac"]
    };

    for ext in order {
        if let Some(file) = files
            .iter()
            .find(|f| f.name.to_lowercase().ends_with(ext))
        {
            let codec = ext.trim_start_matches('.');
            return Some((&file.name, codec));
        }
    }
    None
}

#[async_trait]
impl MetadataCatalog for ArchiveProvider {
    fn name(&self) -> &'static str {
        "archive.org"
    }

    async fn search_tracks(&self, query: &str, limit: usize) -> Result<Vec<Track>, RiffBoxError> {
        let q = format!("mediatype:(audio) AND ({query})");
        let rows = limit.clamp(1, 20).to_string();
        let resp = self
            .client
            .get(ARCHIVE_SEARCH_API)
            .query(&[
                ("q", q.as_str()),
                ("fl[]", "identifier"),
                ("fl[]", "title"),
                ("fl[]", "creator"),
                ("rows", &rows),
                ("output", "json"),
            ])
            .send()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(RiffBoxError::Metadata(format!(
                "archive.org HTTP {}",
                resp.status()
            )));
        }

        let body = resp
            .text()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        parse_archive_docs(&body, limit)
    }
}

#[async_trait]
impl AudioProvider for ArchiveProvider {
    fn name(&self) -> &'static str {
        "archive.org"
    }

    async fn resolve(&self, track: &Track) -> Result<Option<AudioStream>, RiffBoxError> {
        self.resolve_with_quality(track, QualityPreset::Best).await
    }

    async fn resolve_with_quality(
        &self,
        track: &Track,
        quality: QualityPreset,
    ) -> Result<Option<AudioStream>, RiffBoxError> {
        let identifier = if let Some(id) = track
            .mbid
            .as_deref()
            .and_then(|s| s.strip_prefix("archive:"))
        {
            id.to_string()
        } else {
            let query = format!("{} {}", track.artist, track.title);
            let hits = self.search_tracks(&query, 1).await?;
            let Some(first) = hits.into_iter().next() else {
                return Ok(None);
            };
            let Some(id) = first.mbid.and_then(|s| s.strip_prefix("archive:").map(str::to_string))
            else {
                return Ok(None);
            };
            id
        };

        let resp = self
            .client
            .get(format!("{ARCHIVE_META_API}/{identifier}/files"))
            .send()
            .await
            .map_err(|e| RiffBoxError::Provider(e.to_string()))?;

        if !resp.status().is_success() {
            return Ok(None);
        }

        let body = resp
            .text()
            .await
            .map_err(|e| RiffBoxError::Provider(e.to_string()))?;
        let parsed: ArchiveFilesResponse =
            serde_json::from_str(&body).map_err(|e| RiffBoxError::Provider(e.to_string()))?;

        let Some((filename, codec)) = pick_best_audio_file(&parsed.result, quality) else {
            return Ok(None);
        };

        let _ = &parsed.result.first().and_then(|f| f.format.as_ref());
        Ok(Some(AudioStream {
            provider: "archive.org".to_string(),
            uri: format!("https://archive.org/download/{identifier}/{filename}"),
            codec: Some(codec.to_string()),
            bitrate_kbps: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_archive_search_docs() {
        let sample = r#"{
            "response": {
                "docs": [
                    {
                        "identifier": "gd1977-05-08",
                        "title": "Cornell 77",
                        "creator": "Grateful Dead"
                    }
                ]
            }
        }"#;
        let tracks = parse_archive_docs(sample, 5).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].mbid.as_deref(), Some("archive:gd1977-05-08"));
        assert_eq!(tracks[0].artist, "Grateful Dead");
    }

    #[test]
    fn picks_flac_first_for_best_quality() {
        let files = vec![
            ArchiveFile {
                name: "track.mp3".to_string(),
                format: None,
            },
            ArchiveFile {
                name: "track.flac".to_string(),
                format: None,
            },
        ];
        let (name, codec) = pick_best_audio_file(&files, QualityPreset::Best).unwrap();
        assert_eq!(name, "track.flac");
        assert_eq!(codec, "flac");
    }
}
