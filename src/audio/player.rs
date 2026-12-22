//! Playing voice messages through the default speakers, one at a time.
//!
//! Each playback runs on its own thread that owns the output stream. The
//! stream is dropped when the clip ends or has been paused for a while, so the
//! app uses no CPU for audio when nothing plays.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

use super::RATE;
use super::resample::Resampler;
use crate::model::{DecodedAudio, MediaSource};

/// A paused clip lets go of the speakers after this long; play resumes where it was.
const RELEASE_AFTER_PAUSE: Duration = Duration::from_secs(20);
/// A little slack after the end was heard before the stream is dropped.
const DRAIN: Duration = Duration::from_millis(60);
const NO_SEEK: u64 = u64::MAX;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayState {
    pub position_ms: i64,
    pub duration_ms: i64,
    pub playing: bool,
}

#[derive(Default)]
pub struct Player {
    track: Option<Track>,
    error: Option<String>,
}

struct Track {
    key: MediaSource,
    audio: DecodedAudio,
    /// Where playback starts when no engine is running (48 kHz samples).
    pos: u64,
    engine: Option<Engine>,
}

struct Engine {
    shared: Arc<Shared>,
    ctl: Sender<Ctl>,
}

struct Shared {
    /// The sample being heard now (48 kHz).
    position: AtomicU64,
    seek: AtomicU64,
    paused: AtomicBool,
    /// The end of the clip has been heard.
    done: AtomicBool,
    /// The thread has exited and dropped the stream.
    ended: AtomicBool,
    error: Mutex<Option<String>>,
}

enum Ctl {
    Pause,
    Resume,
    Stop,
}

impl Player {
    /// Play `key`, or pause it if it is playing, or resume it if it is paused.
    pub fn toggle(&mut self, key: &MediaSource, audio: &DecodedAudio) {
        self.reap();
        if self.track.as_ref().is_some_and(|t| &t.key == key) {
            let track = self.track.as_mut().unwrap();
            match &track.engine {
                Some(e) if e.shared.paused.load(Ordering::Relaxed) => {
                    tracing::debug!("resume");
                    e.shared.paused.store(false, Ordering::Relaxed);
                    let _ = e.ctl.send(Ctl::Resume);
                }
                Some(e) => {
                    tracing::debug!("pause");
                    e.shared.paused.store(true, Ordering::Relaxed);
                    let _ = e.ctl.send(Ctl::Pause);
                }
                None => {
                    if track.pos >= track.audio.samples.len() as u64 {
                        track.pos = 0;
                    }
                    tracing::debug!(from = track.pos, "play again");
                    track.engine = Some(Engine::start(track.audio.samples.clone(), track.pos));
                }
            }
            return;
        }
        // Not which one: an encrypted clip's link holds its key.
        tracing::debug!("play");
        self.stop();
        let mut track = Track {
            key: key.clone(),
            audio: audio.clone(),
            pos: 0,
            engine: None,
        };
        track.engine = Some(Engine::start(audio.samples.clone(), 0));
        self.track = Some(track);
    }

    /// Move to `frac` (0..=1) of the clip. A clip that is not playing becomes
    /// the current one, paused there.
    pub fn seek(&mut self, key: &MediaSource, audio: &DecodedAudio, frac: f32) {
        self.reap();
        if !self.track.as_ref().is_some_and(|t| &t.key == key) {
            self.stop();
            self.track = Some(Track {
                key: key.clone(),
                audio: audio.clone(),
                pos: 0,
                engine: None,
            });
        }
        let track = self.track.as_mut().unwrap();
        let len = track.audio.samples.len() as u64;
        let target = ((frac.clamp(0.0, 1.0) as f64 * len as f64) as u64).min(len.saturating_sub(1));
        match &track.engine {
            Some(e) => {
                e.shared.position.store(target, Ordering::Relaxed);
                e.shared.seek.store(target, Ordering::Relaxed);
            }
            None => track.pos = target,
        }
    }

    pub fn state(&mut self, key: &MediaSource) -> Option<PlayState> {
        self.reap();
        let track = self.track.as_ref().filter(|t| &t.key == key)?;
        let (pos, playing) = match &track.engine {
            Some(e) => (
                e.shared.position.load(Ordering::Relaxed),
                !e.shared.paused.load(Ordering::Relaxed),
            ),
            None => (track.pos, false),
        };
        Some(PlayState {
            position_ms: (pos * 1000 / RATE as u64) as i64,
            duration_ms: track.audio.duration_ms(),
            playing,
        })
    }

    /// Something is playing, so the UI should keep redrawing.
    pub fn is_playing(&self) -> bool {
        self.track
            .as_ref()
            .and_then(|t| t.engine.as_ref())
            .is_some_and(|e| {
                !e.shared.paused.load(Ordering::Relaxed) && !e.shared.ended.load(Ordering::Relaxed)
            })
    }

    pub fn stop(&mut self) {
        if let Some(e) = self.track.take().and_then(|t| t.engine) {
            let _ = e.ctl.send(Ctl::Stop);
        }
    }

    /// A playback failure the UI has not shown yet.
    pub fn take_error(&mut self) -> Option<String> {
        self.reap();
        self.error.take()
    }

    /// Collect an engine whose thread has finished.
    fn reap(&mut self) {
        let Some(track) = self.track.as_mut() else {
            return;
        };
        let Some(e) = track
            .engine
            .take_if(|e| e.shared.ended.load(Ordering::Relaxed))
        else {
            return;
        };
        if let Some(err) = e
            .shared
            .error
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            self.error = Some(err);
        }
        tracing::debug!(
            done = e.shared.done.load(Ordering::Relaxed),
            position = e.shared.position.load(Ordering::Relaxed),
            "playback ended"
        );
        track.pos = if e.shared.done.load(Ordering::Relaxed) {
            0
        } else {
            e.shared.position.load(Ordering::Relaxed)
        };
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Engine {
    fn start(samples: Arc<[i16]>, from: u64) -> Self {
        let shared = Arc::new(Shared {
            position: AtomicU64::new(from),
            seek: AtomicU64::new(NO_SEEK),
            paused: AtomicBool::new(false),
            done: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            error: Mutex::new(None),
        });
        let (ctl, rx) = mpsc::channel();
        let thread_shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("voice-player".into())
            .spawn(move || {
                if let Err(e) = run(samples, from, &thread_shared, rx) {
                    tracing::warn!(error = %e, "voice playback failed");
                    *thread_shared
                        .error
                        .lock()
                        .unwrap_or_else(|p| p.into_inner()) = Some(format!("{e:#}"));
                }
                thread_shared.ended.store(true, Ordering::Relaxed);
            });
        if let Err(e) = spawned {
            *shared.error.lock().unwrap() = Some(format!("could not start playback: {e}"));
            shared.ended.store(true, Ordering::Relaxed);
        }
        Self { shared, ctl }
    }
}

fn run(samples: Arc<[i16]>, from: u64, shared: &Arc<Shared>, ctl: Receiver<Ctl>) -> Result<()> {
    let device = cpal::default_host()
        .default_output_device()
        .context("No speakers or headphones are available.")?;
    let (config, format) = pick_config(&device)?;
    let rate = config.sample_rate;
    let channels = usize::from(config.channels).max(1);
    let mut feed = Feed::new(samples, from, rate);
    let cb_shared = shared.clone();
    let err_shared = shared.clone();
    let mut reported = 0u32;
    let on_error = move |e: cpal::Error| {
        if !super::is_fatal(&e) {
            reported += 1;
            if reported <= 3 {
                tracing::warn!(error = %e, "speaker glitch");
            }
            return;
        }
        tracing::warn!(error = %e, "speaker error");
        *err_shared.error.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(format!("Playback stopped. {}", speaker_problem(&e)));
    };

    macro_rules! build {
        ($t:ty) => {
            device.build_output_stream(
                config,
                move |data: &mut [$t], info: &cpal::OutputCallbackInfo| {
                    // What is written now is heard this much later.
                    let ts = info.timestamp();
                    let latency = ts.playback.duration_since(ts.callback).as_secs_f64();
                    let latency = (latency * f64::from(rate)).min(f64::from(rate)) as u64;
                    feed.fill(data, channels, latency, &cb_shared)
                },
                on_error,
                None,
            )
        };
    }
    let stream = match format {
        SampleFormat::I8 => build!(i8),
        SampleFormat::I16 => build!(i16),
        SampleFormat::I24 => build!(cpal::I24),
        SampleFormat::I32 => build!(i32),
        SampleFormat::U8 => build!(u8),
        SampleFormat::U16 => build!(u16),
        SampleFormat::U32 => build!(u32),
        SampleFormat::F32 => build!(f32),
        SampleFormat::F64 => build!(f64),
        other => bail!("the speakers use an unsupported sample format ({other})"),
    }
    .map_err(|e| anyhow!(speaker_problem(&e)))?;
    stream.play().map_err(|e| anyhow!(speaker_problem(&e)))?;

    // Watch for a stream that silently stopped moving.
    let mut last = (shared.position.load(Ordering::Relaxed), Instant::now());
    loop {
        if shared
            .error
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
        {
            return Ok(());
        }
        let position = shared.position.load(Ordering::Relaxed);
        if position != last.0 || shared.paused.load(Ordering::Relaxed) {
            last = (position, Instant::now());
        } else if last.1.elapsed() > super::STALL {
            bail!("Playback stopped: the speakers stopped responding.");
        }
        if shared.done.load(Ordering::Relaxed) {
            // Let the last buffer play out, unless told to stop.
            let _ = ctl.recv_timeout(DRAIN);
            return Ok(());
        }
        let wait = if shared.paused.load(Ordering::Relaxed) {
            RELEASE_AFTER_PAUSE
        } else {
            Duration::from_millis(40)
        };
        match ctl.recv_timeout(wait) {
            Ok(Ctl::Pause) => {
                let _ = stream.pause();
            }
            Ok(Ctl::Resume) => {
                last.1 = Instant::now();
                stream.play().map_err(|e| anyhow!(speaker_problem(&e)))?;
            }
            Ok(Ctl::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {
                if shared.paused.load(Ordering::Relaxed) {
                    // Paused for long: release the device, keep the position.
                    return Ok(());
                }
            }
        }
    }
}

/// What to tell the user when the speakers cannot be used.
fn speaker_problem(e: &cpal::Error) -> String {
    use cpal::ErrorKind as K;
    match e.kind() {
        K::DeviceNotAvailable | K::HostUnavailable => {
            "No speakers or headphones are available. Check your sound settings.".into()
        }
        K::DeviceBusy => "The speakers are being used by another app.".into(),
        _ => format!("The speakers could not be used ({e})."),
    }
}

/// The device's default format, at 48 kHz when it can do that (no resampling).
fn pick_config(device: &cpal::Device) -> Result<(StreamConfig, SampleFormat)> {
    let default = device
        .default_output_config()
        .map_err(|e| anyhow!(speaker_problem(&e)))?;
    let preferred = device
        .supported_output_configs()
        .ok()
        .and_then(|mut ranges| {
            ranges
                .find(|r| {
                    r.sample_format() == default.sample_format()
                        && r.channels() == default.channels()
                        && r.min_sample_rate() <= RATE
                        && RATE <= r.max_sample_rate()
                })
                .map(|r| r.with_sample_rate(RATE))
        });
    let chosen = preferred.unwrap_or(default);
    Ok((chosen.config(), chosen.sample_format()))
}

/// Turns the 48 kHz clip into device-rate samples, inside the audio callback.
struct Feed {
    samples: Arc<[i16]>,
    /// Next clip sample to resample.
    pos: usize,
    resampler: Resampler,
    chunk: Vec<f32>,
    out: Vec<f32>,
    read: usize,
    flushed: bool,
    rate: u32,
    /// Clip position of the last start or seek, and device frames written since.
    base: u64,
    written: u64,
    finished: bool,
}

impl Feed {
    fn new(samples: Arc<[i16]>, from: u64, rate: u32) -> Self {
        let mut feed = Self {
            samples,
            pos: 0,
            resampler: Resampler::new(RATE, rate),
            chunk: Vec::with_capacity(480),
            out: Vec::with_capacity(1024),
            read: 0,
            flushed: false,
            rate,
            base: 0,
            written: 0,
            finished: false,
        };
        feed.seek(from);
        feed
    }

    fn seek(&mut self, to: u64) {
        self.pos = (to as usize).min(self.samples.len());
        self.base = self.pos as u64;
        self.written = 0;
        self.finished = false;
        self.resampler.reset();
        self.out.clear();
        self.read = 0;
        self.flushed = false;
    }

    fn next(&mut self) -> Option<f32> {
        while self.read >= self.out.len() {
            self.out.clear();
            self.read = 0;
            let len = self.samples.len();
            if self.pos < len {
                let end = (self.pos + 480).min(len);
                self.chunk.clear();
                self.chunk.extend(
                    self.samples[self.pos..end]
                        .iter()
                        .map(|&s| f32::from(s) / 32768.0),
                );
                self.resampler.process(&self.chunk, &mut self.out);
                self.pos = end;
            } else if !self.flushed {
                self.flushed = true;
                self.resampler.flush(&mut self.out);
            } else {
                return None;
            }
        }
        let v = self.out[self.read];
        self.read += 1;
        Some(v)
    }

    /// Write the next buffer. `latency` is how many frames written before
    /// this call are still waiting to be heard.
    fn fill<T>(&mut self, data: &mut [T], channels: usize, latency: u64, shared: &Shared)
    where
        T: SizedSample + FromSample<f32>,
    {
        let seek = shared.seek.swap(NO_SEEK, Ordering::Relaxed);
        if seek != NO_SEEK {
            self.seek(seek);
        }
        if shared.paused.load(Ordering::Relaxed) {
            data.fill(T::EQUILIBRIUM);
            return;
        }
        for frame in data.chunks_mut(channels) {
            match self.next() {
                Some(v) => frame.fill(T::from_sample(v.clamp(-1.0, 1.0))),
                None => {
                    frame.fill(T::EQUILIBRIUM);
                    self.finished = true;
                }
            }
            self.written += 1;
        }
        let len = self.samples.len() as u64;
        let heard = self.written.saturating_sub(latency);
        let heard = (self.base + heard * u64::from(RATE) / u64::from(self.rate)).min(len);
        shared.position.store(heard, Ordering::Relaxed);
        if self.finished && heard >= len {
            shared.done.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> Shared {
        Shared {
            position: AtomicU64::new(0),
            seek: AtomicU64::new(NO_SEEK),
            paused: AtomicBool::new(false),
            done: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            error: Mutex::new(None),
        }
    }

    fn clip(n: usize) -> Arc<[i16]> {
        (0..n).map(|i| ((i % 100) as i16 - 50) * 300).collect()
    }

    /// Pull the whole clip through the callback in device-sized buffers.
    fn drain(feed: &mut Feed, sh: &Shared, channels: usize) -> Vec<f32> {
        let mut all = Vec::new();
        let mut buf = vec![0f32; 512 * channels];
        while !sh.done.load(Ordering::Relaxed) {
            feed.fill(&mut buf, channels, 0, sh);
            all.extend_from_slice(&buf);
            assert!(all.len() < 10_000_000);
        }
        all
    }

    #[test]
    fn plays_the_whole_clip_at_the_device_rate() {
        for rate in [48_000, 44_100, 96_000] {
            let sh = shared();
            let mut feed = Feed::new(clip(48_000), 0, rate);
            let out = drain(&mut feed, &sh, 2);
            let frames = out.len() / 2;
            // One second of audio, padded with silence to the last buffer.
            assert!(
                frames >= rate as usize && frames < rate as usize + 512,
                "{rate}: {frames}"
            );
            assert!(out.chunks(2).all(|f| f[0] == f[1]));
            assert_eq!(sh.position.load(Ordering::Relaxed), 48_000);
        }
    }

    #[test]
    fn seeking_and_pausing() {
        let sh = shared();
        let mut feed = Feed::new(clip(48_000), 0, 48_000);
        let mut buf = vec![0i16; 480];
        feed.fill(&mut buf, 1, 0, &sh);
        assert_eq!(sh.position.load(Ordering::Relaxed), 480);
        sh.seek.store(24_000, Ordering::Relaxed);
        feed.fill(&mut buf, 1, 0, &sh);
        assert_eq!(sh.position.load(Ordering::Relaxed), 24_480);
        // At 48 kHz the samples come through untouched.
        assert_eq!(buf[0], clip(48_000)[24_000]);
        sh.paused.store(true, Ordering::Relaxed);
        feed.fill(&mut buf, 1, 0, &sh);
        assert!(buf.iter().all(|&s| s == 0));
        assert_eq!(sh.position.load(Ordering::Relaxed), 24_480);
    }

    #[test]
    fn position_waits_for_the_device_latency() {
        let sh = shared();
        let mut feed = Feed::new(clip(9_600), 0, 48_000);
        let mut buf = vec![0f32; 2400];
        feed.fill(&mut buf, 1, 4800, &sh);
        assert_eq!(sh.position.load(Ordering::Relaxed), 0);
        feed.fill(&mut buf, 1, 2400, &sh);
        assert_eq!(sh.position.load(Ordering::Relaxed), 2400);
        let mut calls = 0;
        while !sh.done.load(Ordering::Relaxed) {
            feed.fill(&mut buf, 1, 2400, &sh);
            calls += 1;
        }
        // The last samples are written on the 4th call and heard one buffer later.
        assert_eq!(calls, 3);
        assert_eq!(sh.position.load(Ordering::Relaxed), 9_600);
    }

    #[test]
    fn starting_from_the_middle() {
        let sh = shared();
        let mut feed = Feed::new(clip(48_000), 47_000, 48_000);
        let out = drain(&mut feed, &sh, 1);
        assert!(out.len() >= 1000 && out.len() < 1000 + 512);
    }
}
