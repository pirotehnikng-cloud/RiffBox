use std::path::PathBuf;
use windows::core::HSTRING;
use windows::Foundation::{TimeSpan, Uri};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer};

pub struct WinAudioPlayer {
    player: MediaPlayer,
    temp_dir: PathBuf,
    counter: u64,
    last_file: Option<PathBuf>,
    has_started: bool,
}

impl WinAudioPlayer {
    pub fn new() -> Result<Self, String> {
        let player = MediaPlayer::new().map_err(|e| format!("MediaPlayer init failed: {e}"))?;
        let temp_dir = std::env::temp_dir().join("riffbox");
        let _ = std::fs::create_dir_all(&temp_dir);
        Ok(Self {
            player,
            temp_dir,
            counter: 0,
            last_file: None,
            has_started: false,
        })
    }

    pub fn play_bytes(&mut self, bytes: &[u8], ext: &str, volume: f32) -> Result<(), String> {
        let _ = self.player.Pause();
        let _ = self.player.SetSource(None);
        self.has_started = false;

        self.counter = self.counter.wrapping_add(1);
        let file_path = self
            .temp_dir
            .join(format!("playback_{}.{}", self.counter, ext));
        std::fs::write(&file_path, bytes).map_err(|e| format!("write audio buffer failed: {e}"))?;

        if let Some(old) = self.last_file.replace(file_path.clone()) {
            let _ = std::fs::remove_file(old);
        }

        let abs = std::fs::canonicalize(&file_path).unwrap_or(file_path);
        let path_str = abs.to_string_lossy().replace('\\', "/");
        let clean = path_str.strip_prefix("//?/").unwrap_or(&path_str);
        let uri_str = format!("file:///{clean}");

        let uri =
            Uri::CreateUri(&HSTRING::from(uri_str)).map_err(|e| format!("Uri failed: {e}"))?;
        let source =
            MediaSource::CreateFromUri(&uri).map_err(|e| format!("MediaSource failed: {e}"))?;
        self.player
            .SetSource(&source)
            .map_err(|e| format!("SetSource failed: {e}"))?;
        let _ = self.player.SetVolume(volume.clamp(0.0, 1.0) as f64);
        self.player
            .Play()
            .map_err(|e| format!("Play failed: {e}"))?;
        Ok(())
    }

    pub fn pause(&self) {
        let _ = self.player.Pause();
    }

    pub fn resume(&self) {
        let _ = self.player.Play();
    }

    pub fn stop(&mut self) {
        self.has_started = false;
        let _ = self.player.Pause();
        let _ = self.player.SetSource(None);
    }

    pub fn set_volume(&self, volume: f32) {
        let _ = self.player.SetVolume(volume.clamp(0.0, 1.0) as f64);
    }

    pub fn seek(&self, secs: f32) {
        if let Ok(session) = self.player.PlaybackSession() {
            let ticks = (secs.max(0.0) as f64 * 10_000_000.0) as i64;
            let _ = session.SetPosition(TimeSpan { Duration: ticks });
        }
    }

    pub fn is_finished(&mut self) -> bool {
        let Ok(session) = self.player.PlaybackSession() else {
            return false;
        };
        let Ok(state) = session.PlaybackState() else {
            return false;
        };
        if state == MediaPlaybackState::Playing {
            self.has_started = true;
            return false;
        }
        self.has_started && matches!(state, MediaPlaybackState::None | MediaPlaybackState::Paused)
    }
}
