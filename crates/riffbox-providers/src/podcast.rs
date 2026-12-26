use reqwest::{Client, Proxy};
use riffbox_core::{RiffBoxError, Track};
use std::time::Duration;

/// Fetches audio episodes from a podcast RSS feed URL.
pub async fn fetch_podcast_episodes(
    feed_url: &str,
    proxy_url: Option<&str>,
) -> Result<Vec<Track>, RiffBoxError> {
    let url = feed_url.trim();
    if url.is_empty() {
        return Err(RiffBoxError::Metadata("Empty podcast feed URL".to_string()));
    }
    let mut builder = Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("RiffBox/0.12");
    if let Some(p) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        let proxy = Proxy::all(p).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        builder = builder.proxy(proxy);
    }
    let client = builder
        .build()
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(RiffBoxError::Metadata(format!(
            "Podcast feed returned HTTP {}",
            resp.status()
        )));
    }
    let xml = resp
        .text()
        .await
        .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
    Ok(parse_podcast_rss(&xml))
}

pub fn parse_podcast_rss(xml: &str) -> Vec<Track> {
    let show_title = extract_channel_title(xml).unwrap_or_else(|| "Podcast".to_string());
    let mut tracks = Vec::new();
    let mut rest = xml;

    while let Some(start) = rest.find("<item") {
        let after = &rest[start + 5..];
        let Some(end) = after.find("</item>") else {
            break;
        };
        let block = &after[..end];
        let title = extract_tag(block, "title").unwrap_or_else(|| "Episode".to_string());
        if let Some(audio_url) = extract_enclosure_url(block) {
            let duration_secs = extract_tag(block, "itunes:duration").and_then(|s| parse_dur(&s));
            tracks.push(Track {
                mbid: Some(format!("podcast:{audio_url}")),
                title,
                artist: show_title.clone(),
                album: Some("Podcast".to_string()),
                duration_secs,
            });
        }
        rest = &after[end + 7..];
        if tracks.len() >= 30 {
            break;
        }
    }
    tracks
}

fn extract_channel_title(xml: &str) -> Option<String> {
    let head = xml.split("<item").next().unwrap_or(xml);
    extract_tag(head, "title")
}

fn extract_tag(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)?;
    let raw = block[start..start + end].trim();
    let clean = raw
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
        .unwrap_or(raw)
        .replace("&amp;", "&");
    (!clean.is_empty()).then_some(clean)
}

fn extract_enclosure_url(block: &str) -> Option<String> {
    let pos = block.find("<enclosure")?;
    let slice = &block[pos..];
    let key = "url=\"";
    let start = slice.find(key)? + key.len();
    let end = slice[start..].find('"')?;
    Some(slice[start..start + end].replace("&amp;", "&"))
}

fn parse_dur(raw: &str) -> Option<u32> {
    let parts: Vec<&str> = raw.trim().split(':').collect();
    match parts.len() {
        1 => parts[0].parse::<u32>().ok(),
        2 => {
            let m = parts[0].parse::<u32>().ok()?;
            let s = parts[1].parse::<u32>().ok()?;
            Some(m * 60 + s)
        }
        3 => {
            let h = parts[0].parse::<u32>().ok()?;
            let m = parts[1].parse::<u32>().ok()?;
            let s = parts[2].parse::<u32>().ok()?;
            Some(h * 3600 + m * 60 + s)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_podcast_rss_items() {
        let xml = r#"
        <rss><channel>
            <title>Tech Talk</title>
            <item>
                <title>Ep 1</title>
                <enclosure url="https://cdn.example.com/ep1.mp3" type="audio/mpeg" />
                <itunes:duration>12:30</itunes:duration>
            </item>
        </channel></rss>
        "#;
        let tracks = parse_podcast_rss(xml);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].artist, "Tech Talk");
        assert_eq!(tracks[0].duration_secs, Some(750));
        assert_eq!(
            tracks[0].mbid.as_deref(),
            Some("podcast:https://cdn.example.com/ep1.mp3")
        );
    }
}
