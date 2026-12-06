use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSourceReader, MFAudioFormat_PCM, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Audio, MFShutdown, MFStartup, MFSTARTUP_FULL,
    MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

pub fn decode_bytes_to_pcm(bytes: &[u8], ext: &str) -> Result<(u16, u32, Vec<i16>), String> {
    let dir = std::env::temp_dir().join("riffbox");
    let _ = std::fs::create_dir_all(&dir);
    let tmp = dir.join(format!("mf_decode.{ext}"));
    std::fs::write(&tmp, bytes).map_err(|e| format!("temp write failed: {e}"))?;
    let res = decode_file_to_pcm(&tmp);
    let _ = std::fs::remove_file(&tmp);
    res
}

pub fn decode_file_to_pcm(path: &Path) -> Result<(u16, u32, Vec<i16>), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| format!("MFStartup failed: {e}"))?;
        let result = decode_inner(path);
        let _ = MFShutdown();
        result
    }
}

unsafe fn decode_inner(path: &Path) -> Result<(u16, u32, Vec<i16>), String> {
    let mut wide: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
    wide.push(0);

    let reader: IMFSourceReader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), None)
        .map_err(|e| format!("MFCreateSourceReaderFromURL failed: {e}"))?;

    let stream_idx = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    let partial: IMFMediaType =
        MFCreateMediaType().map_err(|e| format!("MFCreateMediaType failed: {e}"))?;
    partial
        .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
        .map_err(|e| format!("SetGUID major failed: {e}"))?;
    partial
        .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
        .map_err(|e| format!("SetGUID subtype failed: {e}"))?;
    partial
        .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
        .map_err(|e| format!("SetUINT32 bits failed: {e}"))?;

    reader
        .SetCurrentMediaType(stream_idx, None, &partial)
        .map_err(|e| format!("SetCurrentMediaType failed: {e}"))?;

    let out_type = reader
        .GetCurrentMediaType(stream_idx)
        .map_err(|e| format!("GetCurrentMediaType failed: {e}"))?;
    let channels = out_type
        .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
        .map_err(|e| format!("GetUINT32 channels failed: {e}"))? as u16;
    let sample_rate = out_type
        .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
        .map_err(|e| format!("GetUINT32 rate failed: {e}"))?;

    let mut pcm = Vec::new();
    loop {
        let mut flags: u32 = 0;
        let mut sample = None;
        reader
            .ReadSample(
                stream_idx,
                0,
                None,
                Some(&mut flags),
                None,
                Some(&mut sample),
            )
            .map_err(|e| format!("ReadSample failed: {e}"))?;

        if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
            break;
        }

        if let Some(sample) = sample {
            let buffer = sample
                .ConvertToContiguousBuffer()
                .map_err(|e| format!("ConvertToContiguousBuffer failed: {e}"))?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len: u32 = 0;
            buffer
                .Lock(&mut ptr, None, Some(&mut len))
                .map_err(|e| format!("Buffer Lock failed: {e}"))?;

            if !ptr.is_null() && len >= 2 {
                let raw = std::slice::from_raw_parts(ptr, len as usize);
                pcm.reserve(raw.len() / 2);
                for chunk in raw.chunks_exact(2) {
                    pcm.push(i16::from_le_bytes([chunk[0], chunk[1]]));
                }
            }
            let _ = buffer.Unlock();
        }
    }

    if pcm.is_empty() {
        return Err("Media Foundation decoded 0 PCM samples".to_string());
    }

    Ok((channels, sample_rate, pcm))
}
