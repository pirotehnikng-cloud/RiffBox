use async_trait::async_trait;
use riffbox_core::{AudioProvider, AudioStream, RiffBoxError, Track};
use serde::Deserialize;
use tokio::process::Command;

const DURATION_TOLERANCE_SECS: u32 = 12;

/// Audio stream resolver backed by `yt-dlp` (supports YouTube, SoundCloud, Bandcamp, etc.).
pub struct YtDlpProvider {
    binary: String,
}

impl Default for YtDlpProvider {
    fn default() -> Self {
        let exe_name = if cfg!(windows) {
            "yt-dlp.exe"
        } else {
            "yt-dlp"
        };
        let local_bin = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|dir| dir.join(exe_name)))
            .filter(|p| p.exists())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "yt-dlp".to_string());

        Self { binary: local_bin }
    }
}

impl YtDlpProvider {
    pub fn new(binary: impl Into<String>) -> Self {
        Self {
            binary: binary.into(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct YtDlpEntry {
    title: Option<String>,
    url: Option<String>,
    webpage_url: Option<String>,
    duration: Option<f64>,
    acodec: Option<String>,
    abr: Option<f64>,
}

fn is_noisy_title(title: &str) -> bool {
    let lower = title.to_lowercase();
    ["slowed", "sped up", "8d audio", "karaoke", "instrumental"]
        .iter()
        .any(|kw| lower.contains(kw))
}

fn select_best_candidate(lines: &str, target_duration: Option<u32>) -> Option<AudioStream> {
    let mut fallback: Option<AudioStream> = None;

    for line in lines.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(entry) = serde_json::from_str::<YtDlpEntry>(line) else {
            continue;
        };

        let Some(uri) = entry.url.or(entry.webpage_url) else {
            continue;
        };

        if entry.title.as_deref().is_some_and(is_noisy_title) {
            continue;
        }

        let stream = AudioStream {
            provider: "yt-dlp".to_string(),
            uri,
            codec: entry.acodec.filter(|c| c != "none"),
            bitrate_kbps: entry.abr.map(|v| v.round() as u32),
        };

        if let (Some(expected), Some(actual)) = (target_duration, entry.duration) {
            let diff = expected.abs_diff(actual.round() as u32);
            if diff <= DURATION_TOLERANCE_SECS {
                return Some(stream);
            }
            if fallback.is_none() {
                fallback = Some(stream);
            }
        } else {
            return Some(stream);
        }
    }

    fallback
}

#[async_trait]
impl AudioProvider for YtDlpProvider {
    fn name(&self) -> &'static str {
        "yt-dlp"
    }

    async fn resolve(&self, track: &Track) -> Result<Option<AudioStream>, RiffBoxError> {
        let search_query = format!("ytsearch5:{} - {}", track.artist, track.title);

        let output = Command::new(&self.binary)
            .args([
                "--dump-json",
                "--no-playlist",
                "--format",
                "bestaudio[ext=m4a]/bestaudio[ext=mp3]/bestaudio",
                "--quiet",
                &search_query,
            ])
            .output()
            .await
            .map_err(|e| {
                RiffBoxError::Provider(format!(
                    "failed to execute '{}' (is yt-dlp in PATH?): {e}",
                    self.binary
                ))
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(RiffBoxError::Provider(format!(
                "yt-dlp exited with {}: {}",
                output.status,
                stderr.trim()
            )));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(select_best_candidate(&stdout, track.duration_secs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_candidate_matching_target_duration_and_skips_noisy_titles() {
        let lines = concat!(
            r#"{"title":"Song (slowed + reverb)","url":"https://bad.example/1","duration":200.0,"acodec":"opus","abr":128.0}"#,
            "\n",
            r#"{"title":"Song (Live)","url":"https://live.example/2","duration":310.0,"acodec":"opus","abr":128.0}"#,
            "\n",
            r#"{"title":"Song (Official Audio)","url":"https://good.example/3","duration":202.0,"acodec":"opus","abr":160.0}"#
        );

        let stream = select_best_candidate(lines, Some(200)).unwrap();
        assert_eq!(stream.uri, "https://good.example/3");
        assert_eq!(stream.codec.as_deref(), Some("opus"));
        assert_eq!(stream.bitrate_kbps, Some(160));
    }
}
