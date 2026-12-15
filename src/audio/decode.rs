//! Decode a voice message or audio file to mono 48 kHz for playback. Opus (in Ogg)
//! through opus-pure; AAC/MP4 (what Messenger's apps record), MP3, WAV and Vorbis
//! through symphonia.

use std::io::Cursor;

use anyhow::{Context, Result, anyhow, bail};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;

use super::RATE;
use super::resample::Resampler;
use crate::model::DecodedAudio;

/// Longer clips are not played inside the app (they would need hundreds of MB).
pub const MAX_SECONDS: usize = 20 * 60;
const MAX_SAMPLES: usize = MAX_SECONDS * RATE as usize;

pub fn decode(bytes: &[u8]) -> Result<DecodedAudio> {
    let mono = if is_ogg_opus(bytes) {
        decode_opus(bytes)?
    } else {
        decode_other(bytes.to_vec())?
    };
    if mono.is_empty() && !bytes.is_empty() && !is_ogg_opus(bytes) {
        bail!("no audio in this file");
    }
    Ok(DecodedAudio {
        samples: mono.iter().map(|&x| super::to_i16(x)).collect(),
    })
}

/// An Ogg stream whose first packet is an Opus header.
/// The length of an Ogg Opus file from its headers and last page, without decoding it.
pub fn ogg_opus_duration_ms(b: &[u8]) -> Option<i64> {
    if !is_ogg_opus(b) {
        return None;
    }
    let head = b.windows(8).position(|w| w == b"OpusHead")?;
    let pre_skip = u16::from_le_bytes(b.get(head + 10..head + 12)?.try_into().ok()?);
    // The last page that ends a packet carries the final sample position.
    let granule = (0..b.len().saturating_sub(27)).rev().find_map(|i| {
        if &b[i..i + 4] != b"OggS" || b[i + 4] != 0 {
            return None;
        }
        let g = i64::from_le_bytes(b[i + 6..i + 14].try_into().ok()?);
        (g >= 0).then_some(g)
    })?;
    Some((granule - i64::from(pre_skip)).max(0) * 1000 / i64::from(RATE))
}

fn is_ogg_opus(b: &[u8]) -> bool {
    b.starts_with(b"OggS") && b[..b.len().min(200)].windows(8).any(|w| w == b"OpusHead")
}

fn too_long() -> anyhow::Error {
    anyhow!(
        "longer than {} minutes, too long to play here",
        MAX_SECONDS / 60
    )
}

fn decode_opus(bytes: &[u8]) -> Result<Vec<f32>> {
    use opus_pure::{MAX_PACKET_SAMPLES, OggOpusReader, Trim};
    let opus = |e: opus_pure::Error| anyhow!("opus: {e}");
    let mut reader = OggOpusReader::new(Cursor::new(bytes)).map_err(opus)?;
    let channels = usize::from(reader.head().channel_count).max(1);
    let mut decoder = reader.head().decoder(RATE as i32).map_err(opus)?;
    let mut trim = Trim::new(reader.head(), RATE as i32, channels).map_err(opus)?;
    let mut block = vec![0.0f32; MAX_PACKET_SAMPLES * channels];
    let mut out = Vec::new();
    for packet in reader.packets() {
        let packet = match packet {
            Ok(p) => p,
            // A truncated last page: keep what was decoded.
            Err(e) if !out.is_empty() => {
                tracing::debug!(error = %e, "opus stream ended early");
                break;
            }
            Err(e) => return Err(opus(e)),
        };
        let n = decoder
            .decode(&packet.data, MAX_PACKET_SAMPLES, &mut block)
            .map_err(opus)?;
        let kept = trim.keep(&packet, &block[..n * channels]);
        downmix_into(kept, channels, &mut out);
        if out.len() > MAX_SAMPLES {
            return Err(too_long());
        }
    }
    Ok(out)
}

fn decode_other(bytes: Vec<u8>) -> Result<Vec<f32>> {
    let mss = MediaSourceStream::new(
        Box::new(Cursor::new(bytes)),
        MediaSourceStreamOptions::default(),
    );
    let mut format = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .context("unsupported audio format")?;
    let track = format
        .default_track(TrackType::Audio)
        .context("no audio track")?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .context("no audio track")?
        .clone();
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .context("unsupported audio codec")?;

    let mut out = Vec::new();
    let mut resampler: Option<(u32, Resampler)> = None;
    let mut interleaved: Vec<f32> = Vec::new();
    let mut mono: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) if !out.is_empty() => {
                tracing::debug!(error = %e, "audio stream ended early");
                break;
            }
            Err(e) => return Err(e).context("reading the audio"),
        };
        if packet.track_id != track_id {
            continue;
        }
        let buf = match decoder.decode(&packet) {
            Ok(b) => b,
            // A damaged packet: skip it, as players do.
            Err(SymError::DecodeError(e)) => {
                tracing::debug!(error = e, "skipping a bad audio packet");
                continue;
            }
            Err(e) => return Err(e).context("decoding the audio"),
        };
        let rate = buf.spec().rate();
        let channels = buf.spec().channels().count().max(1);
        interleaved.clear();
        buf.copy_to_vec_interleaved::<f32>(&mut interleaved);
        mono.clear();
        downmix_into(&interleaved, channels, &mut mono);
        // (Re)start the resampler when the rate is known or changes.
        if resampler.as_ref().is_none_or(|(r, _)| *r != rate) {
            if let Some((_, mut old)) = resampler.take() {
                old.flush(&mut out);
            }
            resampler = Some((rate, Resampler::new(rate, RATE)));
        }
        if let Some((_, r)) = resampler.as_mut() {
            r.process(&mono, &mut out);
        }
        if out.len() > MAX_SAMPLES {
            return Err(too_long());
        }
    }
    if let Some((_, mut r)) = resampler {
        r.flush(&mut out);
    }
    Ok(out)
}

/// Average the channels of interleaved audio onto `out`.
fn downmix_into(interleaved: &[f32], channels: usize, out: &mut Vec<f32>) {
    if channels <= 1 {
        out.extend_from_slice(interleaved);
        return;
    }
    let k = 1.0 / channels as f32;
    out.extend(
        interleaved
            .chunks_exact(channels)
            .map(|f| f.iter().sum::<f32>() * k),
    );
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A 16-bit PCM WAV file.
    pub(crate) fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&channels.to_le_bytes());
        v.extend_from_slice(&rate.to_le_bytes());
        v.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        v.extend_from_slice(&(channels * 2).to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            v.extend_from_slice(&s.to_le_bytes());
        }
        v
    }

    #[test]
    fn stereo_wav_at_another_rate_becomes_mono_48k() {
        // 0.5 s of 22.05 kHz stereo: left a tone, right silent.
        let n = 11_025;
        let mut s = Vec::with_capacity(n * 2);
        for i in 0..n {
            let x = (2.0 * std::f32::consts::PI * 500.0 * i as f32 / 22_050.0).sin();
            s.push((x * 16_000.0) as i16);
            s.push(0);
        }
        let out = decode(&wav(22_050, 2, &s)).unwrap();
        assert_eq!(out.samples.len(), 24_000);
        let peak = out.samples[1000..23_000]
            .iter()
            .map(|s| s.abs())
            .max()
            .unwrap();
        // Half the left channel's amplitude.
        assert!((7_500..8_500).contains(&peak), "peak {peak}");
    }

    /// What Messenger's phone apps send: AAC in MP4 (1 s, 1 kHz, 16 kHz mono,
    /// made with `ffmpeg -f lavfi -i sine=1000:d=1 -ar 16000 -c:a aac`).
    #[test]
    fn aac_in_mp4_decodes() {
        let out = decode(include_bytes!("testdata/tone-aac.m4a")).unwrap();
        let secs = out.samples.len() as f32 / RATE as f32;
        assert!((0.95..1.1).contains(&secs), "{secs} s");
        let peak = out.samples[4800..40_000]
            .iter()
            .map(|s| s.abs())
            .max()
            .unwrap();
        assert!(peak > 3_000, "peak {peak}");
    }

    #[test]
    fn mp3_decodes() {
        let out = decode(include_bytes!("testdata/tone.mp3")).unwrap();
        let secs = out.samples.len() as f32 / RATE as f32;
        assert!((0.95..1.15).contains(&secs), "{secs} s");
    }

    #[test]
    fn opus_length_comes_from_the_headers() {
        let mut enc = super::super::encode::VoiceEncoder::new().unwrap();
        enc.push(&vec![0.1; 48_000 * 3 + 480]).unwrap();
        let clip = enc.finish().unwrap();
        assert_eq!(ogg_opus_duration_ms(&clip.ogg), Some(3010));
        assert_eq!(clip.duration_ms, 3010);
        assert_eq!(ogg_opus_duration_ms(b"OggS"), None);
        assert_eq!(ogg_opus_duration_ms(&wav(8000, 1, &[0; 100])), None);
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(decode(b"not audio at all").is_err());
        assert!(decode(b"OggS\0\0garbage OpusHead").is_err());
        assert!(decode(&[]).is_err());
    }
}
