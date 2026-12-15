//! Voice clip encoding: mono 48 kHz speech to Opus in an Ogg file, the way the
//! Messenger web upload takes a voice message (`audio/ogg`).

use anyhow::{Context, Result};
use opus_pure::{
    Application, MAX_PACKET_BYTES, OggOpusWriter, OpusEncoder, OpusHead, RateControl, Signal,
};

use super::RATE;
use crate::model::VoiceClip;

/// 20 ms at 48 kHz.
const FRAME: usize = 960;
/// Mono speech: clear at this rate, about 4 KB per second.
const BITRATE: i32 = 32_000;
/// One loudness value per 100 ms for the waveform.
const LEVEL_WINDOW: usize = RATE as usize / 10;

pub struct VoiceEncoder {
    encoder: OpusEncoder,
    writer: OggOpusWriter<Vec<u8>>,
    pre_skip: u64,
    /// Input not yet making a whole frame.
    pending: Vec<f32>,
    packet: Vec<u8>,
    /// Real samples received.
    total: u64,
    levels: Vec<f32>,
    window: Vec<f32>,
}

impl VoiceEncoder {
    pub fn new() -> Result<Self> {
        let mut encoder = OpusEncoder::new(RATE as i32, 1, Application::Voip)
            .map_err(|e| anyhow::anyhow!("opus encoder: {e}"))?;
        encoder.bitrate_bps = BITRATE;
        encoder.rate_control = RateControl::Vbr;
        encoder.signal_type = Some(Signal::Voice);
        let head = OpusHead::for_encoder(&encoder, RATE);
        let pre_skip = u64::from(head.pre_skip);
        let writer =
            OggOpusWriter::new(Vec::new(), head).map_err(|e| anyhow::anyhow!("ogg writer: {e}"))?;
        Ok(Self {
            encoder,
            writer,
            pre_skip,
            pending: Vec::with_capacity(FRAME * 2),
            packet: vec![0; MAX_PACKET_BYTES],
            total: 0,
            levels: Vec::new(),
            window: Vec::with_capacity(LEVEL_WINDOW),
        })
    }

    /// Mono samples at 48 kHz, any amount at a time.
    pub fn push(&mut self, samples: &[f32]) -> Result<()> {
        self.total += samples.len() as u64;
        for chunk in samples.chunks(LEVEL_WINDOW) {
            let room = LEVEL_WINDOW - self.window.len();
            let (a, b) = chunk.split_at(room.min(chunk.len()));
            self.window.extend_from_slice(a);
            if self.window.len() == LEVEL_WINDOW {
                self.levels.push(super::level(&self.window));
                self.window.clear();
                self.window.extend_from_slice(b);
            }
        }
        self.pending.extend_from_slice(samples);
        let whole = self.pending.len() / FRAME * FRAME;
        for i in (0..whole).step_by(FRAME) {
            let n = self
                .encoder
                .encode(&self.pending[i..i + FRAME], FRAME, &mut self.packet)
                .map_err(|e| anyhow::anyhow!("opus encode: {e}"))?;
            self.writer
                .write_packet(&self.packet[..n])
                .map_err(|e| anyhow::anyhow!("ogg write: {e}"))?;
        }
        self.pending.drain(..whole);
        Ok(())
    }

    pub fn duration_ms(&self) -> i64 {
        (self.total * 1000 / RATE as u64) as i64
    }

    /// Loudness of the last 100 ms, for a live meter.
    pub fn last_level(&self) -> f32 {
        self.levels.last().copied().unwrap_or(0.0)
    }

    /// Flush the encoder and close the file so it decodes to exactly the samples
    /// given (opus-pure's "ending the file exactly" recipe).
    pub fn finish(mut self) -> Result<VoiceClip> {
        if !self.window.is_empty() {
            self.levels.push(super::level(&self.window));
        }
        let duration_ms = self.duration_ms();
        // Frames needed so the encoder's delay is flushed out too.
        let frames_total = (self.total + self.pre_skip).div_ceil(FRAME as u64);
        let frames_done = (self.total - self.pending.len() as u64) / FRAME as u64;
        let final_granule = self.pre_skip + self.total;
        let mut block = vec![0.0f32; FRAME];
        for i in frames_done..frames_total {
            let take = self.pending.len().min(FRAME);
            block[..take].copy_from_slice(&self.pending[..take]);
            block[take..].fill(0.0);
            self.pending.drain(..take);
            let n = self
                .encoder
                .encode(&block, FRAME, &mut self.packet)
                .map_err(|e| anyhow::anyhow!("opus encode: {e}"))?;
            let result = if i + 1 == frames_total {
                let left = final_granule as i64 - self.writer.granule();
                self.writer
                    .write_packet_with_duration(&self.packet[..n], left.max(0) as u32)
            } else {
                self.writer.write_packet(&self.packet[..n])
            };
            result.map_err(|e| anyhow::anyhow!("ogg write: {e}"))?;
        }
        let ogg = self
            .writer
            .finish()
            .map_err(|e| anyhow::anyhow!("ogg finish: {e}"))
            .context("closing the voice clip")?;
        Ok(VoiceClip {
            ogg: ogg.into(),
            duration_ms,
            levels: self.levels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::decode;
    use std::f32::consts::PI;

    /// Something speech-like: a gliding pitch with harmonics and a syllable rhythm.
    pub(crate) fn fake_speech(seconds: f32) -> Vec<f32> {
        let n = (seconds * RATE as f32) as usize;
        let mut phase = 0.0f32;
        (0..n)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let f0 = 140.0 + 30.0 * (2.0 * PI * 0.7 * t).sin();
                phase += 2.0 * PI * f0 / RATE as f32;
                let env = (0.5 + 0.5 * (2.0 * PI * 3.0 * t).sin()).powi(2);
                let v: f32 = (1..=8).map(|h| (phase * h as f32).sin() / h as f32).sum();
                0.25 * env * v
            })
            .collect()
    }

    #[test]
    fn a_clip_decodes_back_to_the_same_length_and_loudness() {
        let input = fake_speech(2.5);
        let mut enc = VoiceEncoder::new().unwrap();
        for chunk in input.chunks(441) {
            enc.push(chunk).unwrap();
        }
        assert_eq!(enc.duration_ms(), 2500);
        let clip = enc.finish().unwrap();
        assert_eq!(clip.duration_ms, 2500);
        assert_eq!(clip.levels.len(), 25);
        assert!(&clip.ogg[..4] == b"OggS");
        // About 32 kb/s.
        assert!(clip.ogg.len() < 16_000, "{} bytes", clip.ogg.len());

        let out = decode::decode(&clip.ogg).unwrap();
        assert_eq!(out.samples.len(), input.len(), "gapless length");
        let rms = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
        let got: Vec<f32> = out.samples.iter().map(|&s| s as f32 / 32768.0).collect();
        let (a, b) = (rms(&input), rms(&got));
        assert!((b / a - 1.0).abs() < 0.3, "rms in {a} out {b}");
    }

    /// Writes `target/voice-sample.ogg` for checking with opusinfo/opusdec/ffmpeg:
    /// `cargo test write_a_sample_clip -- --ignored`.
    #[test]
    #[ignore]
    fn write_a_sample_clip() {
        let mut enc = VoiceEncoder::new().unwrap();
        enc.push(&fake_speech(3.0)).unwrap();
        let clip = enc.finish().unwrap();
        std::fs::write("target/voice-sample.ogg", &*clip.ogg).unwrap();
    }

    #[test]
    fn very_short_and_empty_clips_still_make_valid_files() {
        for n in [0usize, 1, 959, 960, 961] {
            let mut enc = VoiceEncoder::new().unwrap();
            enc.push(&vec![0.1; n]).unwrap();
            let clip = enc.finish().unwrap();
            let out = decode::decode(&clip.ogg).unwrap();
            assert_eq!(out.samples.len(), n, "n = {n}");
        }
    }
}
