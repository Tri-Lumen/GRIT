//! Just enough WAV to loop, delay and trim a PCM track.

use crate::tools::{Error, Result};

/// Returns `wav` (16-bit PCM) shifted by `offset` seconds (positive adds
/// leading silence, negative skips into it), optionally repeated, and exactly
/// `seconds` long: a track shorter than the video is padded with silence,
/// because ffmpeg on some Windows and macOS builds never finished muxing one.
pub(crate) fn fit(wav: &[u8], offset: f64, looped: bool, seconds: f64) -> Result<Vec<u8>> {
    let bad = || Error::Invalid("the audio track could not be read or is empty".into());
    let (mut fmt, mut data) = (None, None);
    let mut at = 12;
    while let Some(head) = wav.get(at..at + 8) {
        let len = u32::from_le_bytes(head[4..].try_into().expect("4 bytes")) as usize;
        let body = &wav[at + 8..wav.len().min((at + 8).saturating_add(len))];
        match &head[..4] {
            b"fmt " => fmt = Some(body),
            b"data" => data = Some(body),
            _ => {}
        }
        at = (at + 8).saturating_add(len + len % 2);
    }
    let fmt = fmt.filter(|f| f.len() >= 16).ok_or_else(bad)?;
    let rate = u32::from_le_bytes(fmt[4..8].try_into().expect("4 bytes"));
    let block = usize::from(u16::from_le_bytes([fmt[12], fmt[13]]));
    let data = data.ok_or_else(bad)?;
    if block == 0 || rate == 0 || data.len() < block {
        return Err(bad());
    }
    let source = &data[..data.len() - data.len() % block];
    let frames = |s: f64| (s.max(0.0) * f64::from(rate)).round() as usize * block;

    let total = frames(seconds);
    let mut out = vec![0; frames(offset).min(total)];
    let mut skip = frames(-offset);
    if looped {
        skip %= source.len();
    }
    let mut rest = source.get(skip..).unwrap_or_default();
    while out.len() < total {
        let n = rest.len().min(total - out.len());
        out.extend_from_slice(&rest[..n]);
        if !looped {
            break;
        }
        rest = source;
    }

    out.resize(total, 0);

    let size = u32::try_from(out.len()).ok().filter(|&n| n < u32::MAX - 64).ok_or_else(bad)?;
    let mut file = Vec::with_capacity(out.len() + 44);
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(size + 36).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    // plain PCM tag, whatever extensible tag the decoder wrote
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&fmt[2..16]);
    file.extend_from_slice(b"data");
    file.extend_from_slice(&size.to_le_bytes());
    file.append(&mut out);
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::fit;

    /// Mono, 4 samples per second.
    fn wav(samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut w = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x04\0\0\0\x08\0\0\0\x02\0\x10\0data".to_vec();
        w.extend_from_slice(&(data.len() as u32).to_le_bytes());
        w.extend(data);
        w
    }

    fn samples(w: Vec<u8>) -> Vec<i16> {
        w[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
    }

    #[test]
    fn loops_delays_skips_and_trims() {
        let w = wav(&[1, 2, 3]);
        let run = |offset, looped, secs| samples(fit(&w, offset, looped, secs).unwrap());
        assert_eq!(run(0.0, true, 2.0), [1, 2, 3, 1, 2, 3, 1, 2]);
        assert_eq!(run(0.0, false, 2.0), [1, 2, 3, 0, 0, 0, 0, 0]);
        assert_eq!(run(0.5, false, 2.0), [0, 0, 1, 2, 3, 0, 0, 0]);
        assert_eq!(run(-0.25, true, 1.0), [2, 3, 1, 2]);
        assert_eq!(run(-9.0, false, 1.0), [0, 0, 0, 0]);
        assert_eq!(run(9.0, false, 0.5), [0, 0]);
        assert!(fit(&wav(&[]), 0.0, true, 1.0).is_err());
        assert!(fit(b"nonsense", 0.0, true, 1.0).is_err());
    }
}
