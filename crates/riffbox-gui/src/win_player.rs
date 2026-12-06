use std::path::PathBuf;
use windows::core::HSTRING;
use windows::Foundation::Uri;
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer};

pub struct WinAudioPlayer {
    player: MediaPlayer,
    temp_file: PathBuf,
}

impl WinAudioPlayer {
    pub fn new() -> Result<Self, String> {
        let player = MediaPlayer::new().map_err(|e| format!("MediaPlayer init failed: {e}"))?;
        let dir = std::env::temp_dir().join("riffbox");
        let _ = std::fs::create_dir_all(&dir);
        Ok(Self {
            player,
            temp_file: dir.join("playback_buf.bin"),
        })
    }

    pub fn play_bytes(&mut self, bytes: &[u8], ext: &str, volume: f32) -> Result<(), String> {
        let _ = self.player.Pause();
        let file_path = self.temp_file.with_extension(ext);
        std::fs::write(&file_path, bytes).map_err(|e| format!("write audio buffer failed: {e}"))?;

        let abs = std::fs::canonicalize(&file_path).unwrap_or(file_path);
        let path_str = abs.to_string_lossy().replace('\\', "/");
        let clean = path_str.strip_prefix("//?/").unwrap_or(&path_str);
        let uri_str = format!("file:///{clean}");

        let uri =
            Uri::CreateUri(&HSTRING::from(uri_str)).map_err(|e| format!("Uri failed: {e}"))?;
        let source = MediaSource::CreateFromUri(&uri)
            .map_err(|e| format!("MediaSource failed: {e}"))?;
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

    pub fn stop(&self) {
        let _ = self.player.Pause();
        let _ = self.player.SetSource(None);
    }

    pub fn set_volume(&self, volume: f32) {
        let _ = self.player.SetVolume(volume.clamp(0.0, 1.0) as f64);
    }

    pub fn is_finished(&self) -> bool {
        let Ok(session) = self.player.PlaybackSession() else {
            return false;
        };
        let Ok(state) = session.PlaybackState() else {
            return false;
        };
        matches!(state, MediaPlaybackState::None | MediaPlaybackState::Paused)
    }
}
