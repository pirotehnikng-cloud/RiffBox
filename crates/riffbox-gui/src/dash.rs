/// Converts a YouTube DASH fragmented MP4 (`ftypdash` AAC) buffer into a raw ADTS `.aac` stream.
pub fn dash_m4a_to_adts(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 12 || data.get(4..12) != Some(b"ftypdash") {
        return None;
    }

    let (channels, sample_rate) = find_mp4a_params(data).unwrap_or((2, 44_100));
    let freq_idx = sampling_freq_index(sample_rate);

    let mut adts = Vec::with_capacity(data.len());
    let mut pending_sizes: Vec<usize> = Vec::new();

    for (typ, s, e) in iter_boxes(data, 0, data.len()) {
        if typ == *b"moof" {
            for (t2, s2, e2) in iter_boxes(data, s, e) {
                if t2 != *b"traf" {
                    continue;
                }
                let mut default_size: usize = 0;
                for (t3, s3, e3) in iter_boxes(data, s2, e2) {
                    if t3 == *b"tfhd" && s3 + 8 <= e3 {
                        let flags = read_u32_be(data, s3)? & 0x00FF_FFFF;
                        let mut p = s3 + 8;
                        if flags & 0x01 != 0 {
                            p += 8;
                        }
                        if flags & 0x02 != 0 {
                            p += 4;
                        }
                        if flags & 0x08 != 0 {
                            p += 4;
                        }
                        if flags & 0x10 != 0 && p + 4 <= e3 {
                            default_size = read_u32_be(data, p)? as usize;
                        }
                    } else if t3 == *b"trun" && s3 + 8 <= e3 {
                        let flags = read_u32_be(data, s3)? & 0x00FF_FFFF;
                        let count = read_u32_be(data, s3 + 4)? as usize;
                        let mut p = s3 + 8;
                        if flags & 0x001 != 0 {
                            p += 4;
                        }
                        if flags & 0x004 != 0 {
                            p += 4;
                        }
                        for _ in 0..count {
                            if flags & 0x100 != 0 {
                                p += 4;
                            }
                            let sz = if flags & 0x200 != 0 {
                                if p + 4 > e3 {
                                    break;
                                }
                                let v = read_u32_be(data, p)? as usize;
                                p += 4;
                                v
                            } else {
                                default_size
                            };
                            if flags & 0x400 != 0 {
                                p += 4;
                            }
                            if flags & 0x800 != 0 {
                                p += 4;
                            }
                            if sz > 0 {
                                pending_sizes.push(sz);
                            }
                        }
                    }
                }
            }
        } else if typ == *b"mdat" && !pending_sizes.is_empty() {
            let mut p = s;
            for sz in pending_sizes.drain(..) {
                if p + sz > e {
                    break;
                }
                write_adts_header(&mut adts, sz, freq_idx, channels);
                adts.extend_from_slice(&data[p..p + sz]);
                p += sz;
            }
        }
    }

    (!adts.is_empty()).then_some(adts)
}

fn find_mp4a_params(data: &[u8]) -> Option<(u8, u32)> {
    for (typ, s, e) in iter_boxes(data, 0, data.len()) {
        if typ == *b"moov" {
            return scan_for_mp4a(data, s, e);
        }
    }
    None
}

fn scan_for_mp4a(data: &[u8], start: usize, end: usize) -> Option<(u8, u32)> {
    for (typ, s, e) in iter_boxes(data, start, end) {
        if typ == *b"mp4a" && s + 28 <= e {
            let channels = u16::from_be_bytes([data[s + 16], data[s + 17]]) as u8;
            let sample_rate = u16::from_be_bytes([data[s + 24], data[s + 25]]) as u32;
            if channels > 0 && sample_rate > 0 {
                return Some((channels, sample_rate));
            }
        }
        let child_start = match &typ {
            b"stsd" => s + 8,
            _ => s,
        };
        if matches!(&typ, b"trak" | b"mdia" | b"minf" | b"stbl" | b"stsd") && child_start < e {
            if let Some(found) = scan_for_mp4a(data, child_start, e) {
                return Some(found);
            }
        }
    }
    None
}

fn iter_boxes(data: &[u8], start: usize, end: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos + 8 <= end {
        let sz = read_u32_be(data, pos).unwrap_or(0) as usize;
        if sz < 8 || pos + sz > end {
            break;
        }
        let typ = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        out.push((typ, pos + 8, pos + sz));
        pos += sz;
    }
    out
}

fn read_u32_be(data: &[u8], pos: usize) -> Option<u32> {
    let slice = data.get(pos..pos + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn sampling_freq_index(rate: u32) -> u8 {
    match rate {
        96_000 => 0,
        88_200 => 1,
        64_000 => 2,
        48_000 => 3,
        44_100 => 4,
        32_000 => 5,
        24_000 => 6,
        22_050 => 7,
        16_000 => 8,
        12_000 => 9,
        11_025 => 10,
        8_000 => 11,
        _ => 4,
    }
}

fn write_adts_header(out: &mut Vec<u8>, frame_len: usize, freq_idx: u8, channels: u8) {
    let full = frame_len + 7;
    let profile: u8 = 1; // AAC-LC (object type 2 - 1)
    out.push(0xFF);
    out.push(0xF1);
    out.push((profile << 6) | ((freq_idx & 0x0F) << 2) | ((channels >> 2) & 0x01));
    out.push(((channels & 0x03) << 6) | ((full >> 11) as u8 & 0x03));
    out.push(((full >> 3) & 0xFF) as u8);
    out.push((((full & 0x07) as u8) << 5) | 0x1F);
    out.push(0xFC);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_dash_returns_none() {
        assert!(dash_m4a_to_adts(b"not a dash file").is_none());
    }

    #[test]
    fn generates_valid_adts_sync_header() {
        let mut out = Vec::new();
        write_adts_header(&mut out, 100, 4, 2);
        assert_eq!(out.len(), 7);
        assert_eq!(out[0], 0xFF);
        assert_eq!(out[1], 0xF1);
    }
}
