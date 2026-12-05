use async_trait::async_trait;
use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, Session};
use riffbox_core::{AudioProvider, AudioStream, QualityPreset, RiffBoxError, Track};
use std::path::{Path, PathBuf};
use std::sync::Arc;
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

pub fn encode_torrent_mbid(file_idx: usize, magnet: &str) -> String {
    format!("torrent:{file_idx}:{magnet}")
}

pub fn parse_torrent_mbid(mbid: &str) -> Option<(usize, &str)> {
    let rest = mbid.strip_prefix("torrent:")?;
    let (idx_str, magnet) = rest.split_once(':')?;
    let idx = idx_str.parse::<usize>().ok()?;
    Some((idx, magnet))
}

/// BitTorrent audio provider powered by `librqbit`.
#[derive(Default)]
pub struct TorrentProvider;

impl TorrentProvider {
    pub async fn list_audio_tracks(magnet_or_url: &str) -> Result<Vec<Track>, RiffBoxError> {
        let session = get_session().await?;
        let opts = AddTorrentOptions {
            list_only: true,
            ..Default::default()
        };

        let resp = session
            .add_torrent(AddTorrent::from_url(magnet_or_url), Some(opts))
            .await
            .map_err(|e| RiffBoxError::Metadata(format!("torrent metadata failed: {e}")))?;

        let AddTorrentResponse::ListOnly(list) = resp else {
            return Err(RiffBoxError::Metadata(
                "unexpected torrent response mode".to_string(),
            ));
        };

        let mut tracks = Vec::new();
        for (idx, file_info) in list.info.iter_file_infos().enumerate() {
            let Ok(file_info) = file_info else {
                continue;
            };
            let rel = file_info.relative_filename.to_string_lossy().into_owned();
            if !is_audio_file(&rel) {
                continue;
            }
            let title = Path::new(&rel)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&rel)
                .to_string();

            tracks.push(Track {
                mbid: Some(encode_torrent_mbid(idx, magnet_or_url)),
                title,
                artist: "Torrent".to_string(),
                album: Some(rel),
                duration_secs: None,
            });
        }

        Ok(tracks)
    }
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
        let Some((file_idx, magnet)) = track.mbid.as_deref().and_then(parse_torrent_mbid) else {
            return Ok(None);
        };

        let session = get_session().await?;
        let out_dir = torrent_root_dir().join(format!("file_{file_idx}"));
        let _ = std::fs::create_dir_all(&out_dir);

        let opts = AddTorrentOptions {
            overwrite: true,
            only_files: Some(vec![file_idx]),
            output_folder: Some(out_dir.to_string_lossy().into_owned()),
            ..Default::default()
        };

        let resp = session
            .add_torrent(AddTorrent::from_url(magnet), Some(opts))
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
}
