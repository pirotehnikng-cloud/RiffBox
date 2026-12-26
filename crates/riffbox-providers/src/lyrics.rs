use reqwest::{Client, Proxy};
use riffbox_core::RiffBoxError;
use serde::Deserialize;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct LyricsResult {
    pub artist: String,
    pub title: String,
    pub plain: Option<String>,
    pub synced: Option<String>,
}

#[derive(Deserialize)]
struct LrcLibEntry {
    #[serde(rename = "artistName", default)]
    artist_name: String,
    #[serde(rename = "trackName", default)]
    track_name: String,
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
}

impl LrcLibEntry {
    fn into_result(self) -> Option<LyricsResult> {
        let plain = self.plain_lyrics.filter(|s| !s.trim().is_empty());
        let synced = self.synced_lyrics.filter(|s| !s.trim().is_empty());
        if plain.is_none() && synced.is_none() {
            return None;
        }
        Some(LyricsResult {
            artist: self.artist_name,
            title: self.track_name,
            plain,
            synced,
        })
    }
}

pub async fn fetch_lyrics(
    artist: &str,
    title: &str,
    proxy_url: Option<&str>,
) -> Result<LyricsResult, RiffBoxError> {
    let mut builder = Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("RiffBox/0.11 (https://github.com/pirotehnikng-cloud/RiffBox)");
    if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        let proxy = Proxy::all(url).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        builder = builder.proxy(proxy);
    }
    let client = builder
        .build()
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    let get_resp = client
        .get("https://lrclib.net/api/get")
        .query(&[("artist_name", artist.trim()), ("track_name", title.trim())])
        .send()
        .await;

    if let Ok(resp) = get_resp {
        if resp.status().is_success() {
            if let Ok(entry) = resp.json::<LrcLibEntry>().await {
                if let Some(res) = entry.into_result() {
                    return Ok(res);
                }
            }
        }
    }

    let query = format!("{} {}", artist.trim(), title.trim());
    let search_resp = client
        .get("https://lrclib.net/api/search")
        .query(&[("q", query.trim())])
        .send()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    if !search_resp.status().is_success() {
        return Err(RiffBoxError::Metadata(format!(
            "lrclib returned HTTP {}",
            search_resp.status()
        )));
    }

    let entries = search_resp
        .json::<Vec<LrcLibEntry>>()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    entries
        .into_iter()
        .find_map(LrcLibEntry::into_result)
        .ok_or_else(|| RiffBoxError::Metadata("Lyrics not found".to_string()))
}

#[derive(Debug, Clone)]
pub struct SyncedLine {
    pub time_secs: f32,
    pub text: String,
}

/// Parses `[mm:ss.xx]` LRC timestamps into sorted `(time_secs, text)` entries.
pub fn parse_synced_lrc(synced: &str) -> Vec<SyncedLine> {
    let mut out = Vec::new();
    for line in synced.lines() {
        let trimmed = line.trim();
        if let Some(after_open) = trimmed.strip_prefix('[') {
            if let Some((tag, text)) = after_open.split_once(']') {
                if let Some((min_s, sec_s)) = tag.split_once(':') {
                    if let (Ok(m), Ok(s)) = (min_s.parse::<f32>(), sec_s.parse::<f32>()) {
                        let clean = text.trim();
                        if !clean.is_empty() {
                            out.push(SyncedLine {
                                time_secs: m * 60.0 + s,
                                text: clean.to_string(),
                            });
                        }
                    }
                }
            }
        }
    }
    out
}

/// Strips `[mm:ss.xx]` LRC timestamps so synced lyrics can be displayed cleanly as plain text.
pub fn strip_lrc_timestamps(synced: &str) -> String {
    synced
        .lines()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                if let Some(end) = trimmed.find(']') {
                    return trimmed[end + 1..].trim();
                }
            }
            trimmed
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_lrc_timestamps_cleanly() {
        let raw = "[00:12.34] First line\n[00:15.00] Second line\n";
        assert_eq!(strip_lrc_timestamps(raw), "First line\nSecond line");
        let parsed = parse_synced_lrc(raw);
        assert_eq!(parsed.len(), 2);
        assert!((parsed[0].time_secs - 12.34).abs() < 0.01);
        assert_eq!(parsed[1].text, "Second line");
    }
}
