use async_trait::async_trait;
use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, Session};
use reqwest::{Client, Proxy};
use riffbox_core::{AudioProvider, AudioStream, QualityPreset, RiffBoxError, Track};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::OnceCell;

static TORRENT_SESSION: OnceCell<Arc<Session>> = OnceCell::const_new();

fn torrent_root_dir() -> PathBuf {
    std::env::temp_dir().join("riffbox_torrents")
}

async fn get_session() -> Result<Arc<Session>, RiffBoxError> {
    TORRENT_SESSION
        .get_or_try_init(|| async {
            let root = torrent_root_dir();
            let _ = std::fs::create_dir_all(&root);
            Session::new(root)
                .await
                .map_err(|e| RiffBoxError::Provider(format!("librqbit init failed: {e}")))
        })
        .await
        .map(Arc::clone)
}

fn is_audio_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".flac", ".mp3", ".m4a", ".ogg", ".wav", ".aac"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn codec_from_name(name: &str) -> Option<String> {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
}

pub fn encode_torrent_mbid(file_idx: usize, source: &str) -> String {
    format!("torrent:{file_idx}:{source}")
}

pub fn parse_torrent_mbid(mbid: &str) -> Option<(usize, &str)> {
    let rest = mbid.strip_prefix("torrent:")?;
    let (idx_str, source) = rest.split_once(':')?;
    let idx = idx_str.parse::<usize>().ok()?;
    Some((idx, source))
}

#[derive(Debug, Clone)]
pub struct TorznabItem {
    pub title: String,
    pub link: String,
    pub seeders: u32,
}

/// BitTorrent audio provider powered by `librqbit` with optional Torznab search.
#[derive(Default)]
pub struct TorrentProvider {
    download_dir: Option<PathBuf>,
}

impl TorrentProvider {
    pub fn with_download_dir(dir: Option<&str>) -> Self {
        let download_dir = dir
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        Self { download_dir }
    }

    pub async fn list_audio_tracks(source: &str) -> Result<Vec<Track>, RiffBoxError> {
        let session = get_session().await?;
        let opts = AddTorrentOptions {
            list_only: true,
            ..Default::default()
        };

        let add = if Path::new(source).is_file() {
            let bytes = std::fs::read(source)
                .map_err(|e| RiffBoxError::Metadata(format!("failed to read .torrent: {e}")))?;
            AddTorrent::from_bytes(bytes)
        } else {
            AddTorrent::from_url(source)
        };

        let resp = session
            .add_torrent(add, Some(opts))
            .await
            .map_err(|e| RiffBoxError::Metadata(format!("torrent metadata failed: {e}")))?;

        let AddTorrentResponse::ListOnly(list) = resp else {
            return Err(RiffBoxError::Metadata(
                "unexpected torrent response mode".to_string(),
            ));
        };

        let mut tracks = Vec::new();
        for (idx, file_details) in list.info.iter_file_details().enumerate() {
            let rel = file_details.filename.to_string();
            if !is_audio_file(&rel) {
                continue;
            }
            let title = Path::new(&rel)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&rel)
                .to_string();

            tracks.push(Track {
                mbid: Some(encode_torrent_mbid(idx, source)),
                title,
                artist: "Torrent".to_string(),
                album: Some(rel),
                duration_secs: None,
            });
        }

        Ok(tracks)
    }

    pub async fn search_torznab(
        base_url: &str,
        api_key: &str,
        query: &str,
        proxy_url: Option<&str>,
    ) -> Result<Vec<TorznabItem>, RiffBoxError> {
        let mut builder = Client::builder().timeout(Duration::from_secs(12));
        if let Some(url) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
            let proxy = Proxy::all(url).map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
            builder = builder.proxy(proxy);
        }
        let client = builder
            .build()
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

        let mut params = vec![("t", "search"), ("q", query), ("cat", "3000")];
        if !api_key.trim().is_empty() {
            params.push(("apikey", api_key.trim()));
        }

        let resp = client
            .get(base_url.trim())
            .query(&params)
            .send()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(RiffBoxError::Metadata(format!(
                "Torznab returned HTTP {}",
                resp.status()
            )));
        }

        let xml = resp
            .text()
            .await
            .map_err(|e| RiffBoxError::Metadata(e.to_string()))?;
        Ok(parse_torznab_xml(&xml))
    }
}

fn parse_torznab_xml(xml: &str) -> Vec<TorznabItem> {
    let mut items = Vec::new();
    let mut rest = xml;

    while let Some(start) = rest.find("<item>") {
        let after = &rest[start + 6..];
        let Some(end) = after.find("</item>") else {
            break;
        };
        let block = &after[..end];
        let title = extract_xml_tag(block, "title").unwrap_or_default();
        let magnet = extract_attr_value(block, "magneturl")
            .or_else(|| extract_enclosure_url(block))
            .or_else(|| extract_xml_tag(block, "link"))
            .unwrap_or_default();
        let seeders = extract_attr_value(block, "seeders")
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);

        if !magnet.is_empty() {
            items.push(TorznabItem {
                title,
                link: magnet,
                seeders,
            });
        }
        rest = &after[end + 7..];
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.seeders));
    items
}

fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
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
    Some(clean)
}

fn extract_attr_value(block: &str, attr_name: &str) -> Option<String> {
    let needle = format!("name=\"{attr_name}\"");
    let pos = block.find(&needle)?;
    let slice = &block[pos..];
    let val_key = "value=\"";
    let v_start = slice.find(val_key)? + val_key.len();
    let v_end = slice[v_start..].find('"')?;
    Some(slice[v_start..v_start + v_end].replace("&amp;", "&"))
}

fn extract_enclosure_url(block: &str) -> Option<String> {
    let pos = block.find("<enclosure")?;
    let slice = &block[pos..];
    let key = "url=\"";
    let start = slice.find(key)? + key.len();
    let end = slice[start..].find('"')?;
    Some(slice[start..start + end].replace("&amp;", "&"))
}

fn find_first_audio_file(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_first_audio_file(&path) {
                return Some(found);
            }
        } else if path.to_str().is_some_and(is_audio_file) {
            return Some(path);
        }
    }
    None
}

#[async_trait]
impl AudioProvider for TorrentProvider {
    fn name(&self) -> &'static str {
        "librqbit"
    }

    async fn resolve(&self, track: &Track) -> Result<Option<AudioStream>, RiffBoxError> {
        self.resolve_with_quality(track, QualityPreset::Best).await
    }

    async fn resolve_with_quality(
        &self,
        track: &Track,
        _quality: QualityPreset,
    ) -> Result<Option<AudioStream>, RiffBoxError> {
        let Some((file_idx, source)) = track.mbid.as_deref().and_then(parse_torrent_mbid) else {
            return Ok(None);
        };

        let session = get_session().await?;
        let base_dir = self.download_dir.clone().unwrap_or_else(torrent_root_dir);
        let out_dir = base_dir.join(format!("file_{file_idx}"));
        let _ = std::fs::create_dir_all(&out_dir);

        let opts = AddTorrentOptions {
            overwrite: true,
            only_files: Some(vec![file_idx]),
            output_folder: Some(out_dir.to_string_lossy().into_owned()),
            ..Default::default()
        };

        let add = if Path::new(source).is_file() {
            let bytes = std::fs::read(source)
                .map_err(|e| RiffBoxError::Provider(format!("failed to read .torrent: {e}")))?;
            AddTorrent::from_bytes(bytes)
        } else {
            AddTorrent::from_url(source)
        };

        let resp = session
            .add_torrent(add, Some(opts))
            .await
            .map_err(|e| RiffBoxError::Provider(format!("torrent add failed: {e}")))?;

        let Some(handle) = resp.into_handle() else {
            return Err(RiffBoxError::Provider(
                "torrent handle unavailable".to_string(),
            ));
        };

        handle
            .wait_until_completed()
            .await
            .map_err(|e| RiffBoxError::Provider(format!("torrent download failed: {e}")))?;

        let file_path = find_first_audio_file(&out_dir).ok_or_else(|| {
            RiffBoxError::StreamNotFound("downloaded torrent audio file not found".to_string())
        })?;

        let codec = codec_from_name(&file_path.to_string_lossy());
        Ok(Some(AudioStream {
            provider: "librqbit".to_string(),
            uri: format!("file://{}", file_path.display()),
            codec,
            bitrate_kbps: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_torrent_mbid() {
        let encoded = encode_torrent_mbid(4, "magnet:?xt=urn:btih:abc");
        let (idx, magnet) = parse_torrent_mbid(&encoded).unwrap();
        assert_eq!(idx, 4);
        assert_eq!(magnet, "magnet:?xt=urn:btih:abc");
    }

    #[test]
    fn parses_torznab_xml_and_sorts_by_seeders() {
        let xml = r#"
        <rss><channel>
            <item>
                <title>Album MP3</title>
                <torznab:attr name="magneturl" value="magnet:?xt=urn:btih:111&amp;dn=mp3" />
                <torznab:attr name="seeders" value="5" />
            </item>
            <item>
                <title>Album FLAC</title>
                <torznab:attr name="magneturl" value="magnet:?xt=urn:btih:222" />
                <torznab:attr name="seeders" value="42" />
            </item>
        </channel></rss>
        "#;
        let items = parse_torznab_xml(xml);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Album FLAC");
        assert_eq!(items[0].seeders, 42);
        assert_eq!(items[1].link, "magnet:?xt=urn:btih:111&dn=mp3");
    }
}
