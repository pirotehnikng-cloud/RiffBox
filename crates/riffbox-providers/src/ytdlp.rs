use async_trait::async_trait;
use reqwest::{Client, Proxy};
use riffbox_core::{AudioProvider, AudioStream, QualityPreset, RiffBoxError, Track};
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;
use tokio::process::Command;

const DURATION_TOLERANCE_SECS: u32 = 12;

#[cfg(all(feature = "embed-ytdlp", target_os = "windows"))]
const EMBEDDED_YTDLP: Option<&[u8]> = Some(include_bytes!("../embedded/yt-dlp.exe"));
#[cfg(all(feature = "embed-ytdlp", not(target_os = "windows")))]
const EMBEDDED_YTDLP: Option<&[u8]> = Some(include_bytes!("../embedded/yt-dlp"));
#[cfg(not(feature = "embed-ytdlp"))]
const EMBEDDED_YTDLP: Option<&[u8]> = None;

/// Audio stream resolver backed by `yt-dlp` (supports YouTube, SoundCloud, Bandcamp, etc.).
pub struct YtDlpProvider {
    binary: String,
    proxy_url: Option<String>,
    search_prefix: &'static str,
    provider_label: &'static str,
}

impl Default for YtDlpProvider {
    fn default() -> Self {
        Self::with_proxy(None)
    }
}

impl YtDlpProvider {
    pub fn new(binary: impl Into<String>) -> Self {
        Self {
            binary: binary.into(),
            proxy_url: None,
            search_prefix: "ytsearch3",
            provider_label: "yt-dlp",
        }
    }

    pub fn with_proxy(proxy_url: Option<&str>) -> Self {
        Self::with_source(proxy_url, "ytsearch3", "yt-dlp")
    }

    pub fn soundcloud(proxy_url: Option<&str>) -> Self {
        Self::with_source(proxy_url, "scsearch3", "soundcloud")
    }

    fn with_source(
        proxy_url: Option<&str>,
        search_prefix: &'static str,
        provider_label: &'static str,
    ) -> Self {
        let local = ytdlp_install_path();
        let binary = if local.exists() {
            local.to_string_lossy().into_owned()
        } else if let Some(embedded_path) = ensure_embedded_ytdlp() {
            embedded_path.to_string_lossy().into_owned()
        } else {
            "yt-dlp".to_string()
        };
        Self {
            binary,
            proxy_url: proxy_url
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            search_prefix,
            provider_label,
        }
    }

    pub async fn download_page_url(
        &self,
        page_url: &str,
        quality: QualityPreset,
        provider_name: &str,
        codec_hint: Option<String>,
        bitrate_hint: Option<u32>,
    ) -> Result<Option<AudioStream>, RiffBoxError> {
        let fmt = format_selector(quality);
        let cache_dir = std::env::temp_dir().join("riffbox").join("cache");
        let _ = std::fs::create_dir_all(&cache_dir);
        let out_template = cache_dir.join("%(id)s.%(ext)s");
        let mut dl_args = vec![
            "--no-playlist".to_string(),
            "--format".to_string(),
            fmt.to_string(),
            "--output".to_string(),
            out_template.to_string_lossy().into_owned(),
            "--print".to_string(),
            "after_move:filepath".to_string(),
            "--quiet".to_string(),
        ];
        if let Some(proxy) = &self.proxy_url {
            dl_args.push("--proxy".to_string());
            dl_args.push(proxy.clone());
        }
        dl_args.push(page_url.to_string());

        let mut dl_cmd = Command::new(&self.binary);
        dl_cmd.args(&dl_args);
        #[cfg(windows)]
        {
            dl_cmd.creation_flags(0x0800_0000);
        }
        let dl_output = dl_cmd
            .output()
            .await
            .map_err(|e| RiffBoxError::Provider(format!("yt-dlp download failed to start: {e}")))?;
        if !dl_output.status.success() {
            let stderr = String::from_utf8_lossy(&dl_output.stderr);
            return Err(RiffBoxError::Provider(format!(
                "yt-dlp download exited with {}: {}",
                dl_output.status,
                stderr.trim()
            )));
        }

        let dl_stdout = String::from_utf8_lossy(&dl_output.stdout);
        let file_path = dl_stdout.lines().last().map(str::trim).unwrap_or("");
        if file_path.is_empty() {
            return Ok(None);
        }

        Ok(Some(AudioStream {
            provider: provider_name.to_string(),
            uri: format!("file://{file_path}"),
            codec: codec_hint,
            bitrate_kbps: bitrate_hint,
        }))
    }
}

fn ensure_embedded_ytdlp() -> Option<PathBuf> {
    let bytes = EMBEDDED_YTDLP?;
    let exe_name = if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    };
    let dir = std::env::temp_dir().join("riffbox");
    let _ = std::fs::create_dir_all(&dir);
    let target = dir.join(exe_name);

    let needs_write = std::fs::metadata(&target)
        .map(|m| m.len() != bytes.len() as u64)
        .unwrap_or(true);
    if needs_write {
        std::fs::write(&target, bytes).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755));
        }
    }

    Some(target)
}

pub fn ytdlp_install_path() -> PathBuf {
    let exe_name = if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join(exe_name)))
        .unwrap_or_else(|| PathBuf::from(exe_name))
}

pub fn is_ytdlp_available() -> bool {
    if cfg!(feature = "embed-ytdlp") || ytdlp_install_path().exists() {
        return true;
    }
    std::process::Command::new("yt-dlp")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

pub async fn download_ytdlp(proxy_url: Option<&str>) -> Result<PathBuf, RiffBoxError> {
    let url = if cfg!(windows) {
        "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe"
    } else if cfg!(target_os = "macos") {
        "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos"
    } else {
        "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux"
    };

    let mut builder = Client::builder().timeout(Duration::from_secs(120));
    if let Some(proxy) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        let parsed = Proxy::all(proxy).map_err(|e| RiffBoxError::Provider(e.to_string()))?;
        builder = builder.proxy(parsed);
    }
    let client = builder
        .build()
        .map_err(|e| RiffBoxError::Provider(e.to_string()))?;

    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| RiffBoxError::Provider(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(RiffBoxError::Provider(format!(
            "yt-dlp download HTTP {}",
            resp.status()
        )));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| RiffBoxError::Provider(e.to_string()))?;

    let target = ytdlp_install_path();
    tokio::fs::write(&target, &bytes)
        .await
        .map_err(|e| RiffBoxError::Provider(e.to_string()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o755);
        let _ = std::fs::set_permissions(&target, perms);
    }

    Ok(target)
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

struct SelectedCandidate {
    page_url: String,
    codec: Option<String>,
    bitrate_kbps: Option<u32>,
}

fn is_noisy_title(title: &str) -> bool {
    let lower = title.to_lowercase();
    ["slowed", "sped up", "8d audio", "karaoke", "instrumental"]
        .iter()
        .any(|kw| lower.contains(kw))
}

fn format_selector(quality: QualityPreset) -> &'static str {
    match quality {
        QualityPreset::Best => "bestaudio[ext=m4a]/bestaudio[ext=mp3]/bestaudio",
        QualityPreset::High320 => "bestaudio[abr<=320][ext=m4a]/bestaudio[abr<=320]/bestaudio",
        QualityPreset::Medium192 => "bestaudio[abr<=192][ext=m4a]/bestaudio[abr<=192]/bestaudio",
        QualityPreset::Low128 => "bestaudio[abr<=128][ext=m4a]/bestaudio[abr<=128]/bestaudio",
    }
}

fn pick_candidate(lines: &str, target_duration: Option<u32>) -> Option<SelectedCandidate> {
    let mut fallback: Option<SelectedCandidate> = None;

    for line in lines.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(entry) = serde_json::from_str::<YtDlpEntry>(line) else {
            continue;
        };

        let Some(page_url) = entry.webpage_url.or(entry.url) else {
            continue;
        };

        if entry.title.as_deref().is_some_and(is_noisy_title) {
            continue;
        }

        let candidate = SelectedCandidate {
            page_url,
            codec: entry.acodec.filter(|c| c != "none"),
            bitrate_kbps: entry.abr.map(|v| v.round() as u32),
        };

        if let (Some(expected), Some(actual)) = (target_duration, entry.duration) {
            let diff = expected.abs_diff(actual.round() as u32);
            if diff <= DURATION_TOLERANCE_SECS {
                return Some(candidate);
            }
            if fallback.is_none() {
                fallback = Some(candidate);
            }
        } else {
            return Some(candidate);
        }
    }

    fallback
}

#[cfg(test)]
fn select_best_candidate(lines: &str, target_duration: Option<u32>) -> Option<AudioStream> {
    pick_candidate(lines, target_duration).map(|c| AudioStream {
        provider: "yt-dlp".to_string(),
        uri: c.page_url,
        codec: c.codec,
        bitrate_kbps: c.bitrate_kbps,
    })
}

#[async_trait]
impl AudioProvider for YtDlpProvider {
    fn name(&self) -> &'static str {
        self.provider_label
    }

    async fn resolve(&self, track: &Track) -> Result<Option<AudioStream>, RiffBoxError> {
        self.resolve_with_quality(track, QualityPreset::Best).await
    }

    async fn resolve_with_quality(
        &self,
        track: &Track,
        quality: QualityPreset,
    ) -> Result<Option<AudioStream>, RiffBoxError> {
        let search_query = format!("{}:{} - {}", self.search_prefix, track.artist, track.title);
        let fmt = format_selector(quality);
        let mut args = vec![
            "--dump-json".to_string(),
            "--no-playlist".to_string(),
            "--format".to_string(),
            fmt.to_string(),
            "--quiet".to_string(),
        ];
        if let Some(proxy) = &self.proxy_url {
            args.push("--proxy".to_string());
            args.push(proxy.clone());
        }
        args.push(search_query);

        let mut cmd = Command::new(&self.binary);
        cmd.args(&args);
        #[cfg(windows)]
        {
            cmd.creation_flags(0x0800_0000);
        }
        let output = cmd.output().await.map_err(|e| {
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
        let Some(candidate) = pick_candidate(&stdout, track.duration_secs) else {
            return Ok(None);
        };

        let cache_dir = std::env::temp_dir().join("riffbox").join("cache");
        let _ = std::fs::create_dir_all(&cache_dir);
        let out_template = cache_dir.join("%(id)s.%(ext)s");
        let mut dl_args = vec![
            "--no-playlist".to_string(),
            "--format".to_string(),
            fmt.to_string(),
            "--output".to_string(),
            out_template.to_string_lossy().into_owned(),
            "--print".to_string(),
            "after_move:filepath".to_string(),
            "--quiet".to_string(),
        ];
        if let Some(proxy) = &self.proxy_url {
            dl_args.push("--proxy".to_string());
            dl_args.push(proxy.clone());
        }
        dl_args.push(candidate.page_url);

        let mut dl_cmd = Command::new(&self.binary);
        dl_cmd.args(&dl_args);
        #[cfg(windows)]
        {
            dl_cmd.creation_flags(0x0800_0000);
        }
        let dl_output = dl_cmd
            .output()
            .await
            .map_err(|e| RiffBoxError::Provider(format!("yt-dlp download failed to start: {e}")))?;
        if !dl_output.status.success() {
            let stderr = String::from_utf8_lossy(&dl_output.stderr);
            return Err(RiffBoxError::Provider(format!(
                "yt-dlp download exited with {}: {}",
                dl_output.status,
                stderr.trim()
            )));
        }

        let dl_stdout = String::from_utf8_lossy(&dl_output.stdout);
        let file_path = dl_stdout.lines().last().map(str::trim).unwrap_or("");
        if file_path.is_empty() {
            return Ok(None);
        }

        Ok(Some(AudioStream {
            provider: self.provider_label.to_string(),
            uri: format!("file://{file_path}"),
            codec: candidate.codec,
            bitrate_kbps: candidate.bitrate_kbps,
        }))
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
