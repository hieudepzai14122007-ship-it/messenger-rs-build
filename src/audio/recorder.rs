//! Recording a voice message from the default microphone.
//!
//! The device callback only converts to mono and hands buffers over; a worker
//! thread resamples to 48 kHz and encodes as it goes, so stopping is instant and
//! nothing but the small Opus file is kept in memory.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};

use super::encode::VoiceEncoder;
use super::resample::Resampler;
use crate::model::VoiceClip;

/// Messenger plays long voice messages, but a 15-minute cap keeps uploads small.
pub const MAX_DURATION_MS: i64 = 15 * 60 * 1000;
/// Shorter than this is almost always a misclick.
pub const MIN_DURATION_MS: i64 = 700;
/// A sample louder than this (-60 dBFS) is sound, however quiet the microphone.
const SOUND: f32 = 0.001;

#[derive(Default)]
struct Shared {
    /// Last 100 ms loudness, f32 bits.
    level: AtomicU32,
    elapsed_ms: AtomicI64,
    /// Anything above silence was heard (a muted or forbidden microphone records zeros).
    heard: AtomicBool,
    full: AtomicBool,
    error: Mutex<Option<String>>,
}

enum Stop {
    Keep,
    Discard,
}

pub struct Recording {
    shared: Arc<Shared>,
    stop: Sender<Stop>,
    result: Receiver<Result<VoiceClip>>,
    thread: Option<JoinHandle<()>>,
    pub device_name: String,
}

impl Recording {
    /// Open the default microphone and start recording. Fails right away when
    /// there is no microphone or it cannot be opened.
    pub fn start() -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let (stop_tx, stop_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let (started_tx, started_rx) = mpsc::channel();
        let worker_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("voice-recorder".into())
            .spawn(move || worker(worker_shared, stop_rx, result_tx, started_tx))
            .context("starting the recorder")?;
        let device_name = match started_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(name)) => name,
            Ok(Err(e)) => {
                let _ = thread.join();
                return Err(e);
            }
            Err(_) => bail!("the microphone did not start"),
        };
        Ok(Self {
            shared,
            stop: stop_tx,
            result: result_rx,
            thread: Some(thread),
            device_name,
        })
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level.load(Ordering::Relaxed))
    }

    pub fn elapsed_ms(&self) -> i64 {
        self.shared.elapsed_ms.load(Ordering::Relaxed)
    }

    /// The length limit was reached; recording stopped by itself.
    pub fn is_full(&self) -> bool {
        self.shared.full.load(Ordering::Relaxed)
    }

    /// The device failed mid-recording (unplugged, taken by another app...).
    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().unwrap().clone()
    }

    /// Stop and return the voice message.
    pub fn finish(mut self) -> Result<VoiceClip> {
        let _ = self.stop.send(Stop::Keep);
        let result = self
            .result
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| anyhow!("the recorder did not finish"))
            .and_then(|r| r);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let clip = result?;
        if !self.shared.heard.load(Ordering::Relaxed) {
            bail!(
                "Nothing was recorded. Check that the microphone is on, not muted, and allowed for this app."
            );
        }
        Ok(clip)
    }

    pub fn cancel(mut self) {
        let _ = self.stop.send(Stop::Discard);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.stop.send(Stop::Discard);
    }
}

fn worker(
    shared: Arc<Shared>,
    stop: Receiver<Stop>,
    result: Sender<Result<VoiceClip>>,
    started: Sender<Result<String>>,
) {
    let (tx, rx) = mpsc::sync_channel::<Vec<f32>>(256);
    let opened = open_input(tx, shared.clone());
    let (stream, rate, name) = match opened {
        Ok(v) => v,
        Err(e) => {
            let _ = started.send(Err(e));
            return;
        }
    };
    let mut encoder = match VoiceEncoder::new() {
        Ok(e) => e,
        Err(e) => {
            let _ = started.send(Err(e));
            return;
        }
    };
    if let Err(e) = stream.play() {
        let _ = started.send(Err(anyhow!(mic_problem(&e))));
        return;
    }
    tracing::info!(device = %name, rate, "recording a voice message");
    let _ = started.send(Ok(name));

    let mut resampler = Resampler::new(rate, super::RATE);
    let mut buf = Vec::new();
    let mut feed = |chunk: &[f32], encoder: &mut VoiceEncoder, flush: bool| -> Result<()> {
        buf.clear();
        resampler.process(chunk, &mut buf);
        if flush {
            resampler.flush(&mut buf);
        }
        let room = (MAX_DURATION_MS - encoder.duration_ms()).max(0) as usize * 48;
        buf.truncate(room);
        encoder.push(&buf)
    };

    let mut stream = Some(stream);
    let mut failed = None;
    let mut last_sound = Instant::now();
    let keep = loop {
        match stop.try_recv() {
            Ok(Stop::Keep) => break true,
            Ok(Stop::Discard) | Err(mpsc::TryRecvError::Disconnected) => break false,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        match rx.recv_timeout(Duration::from_millis(30)) {
            Ok(chunk) => {
                last_sound = Instant::now();
                if shared.full.load(Ordering::Relaxed) {
                    continue;
                }
                if let Err(e) = feed(&chunk, &mut encoder, false) {
                    failed = Some(e);
                    break true;
                }
                shared
                    .level
                    .store(encoder.last_level().to_bits(), Ordering::Relaxed);
                if has_sound(&chunk) {
                    shared.heard.store(true, Ordering::Relaxed);
                }
                shared
                    .elapsed_ms
                    .store(encoder.duration_ms(), Ordering::Relaxed);
                if encoder.duration_ms() >= MAX_DURATION_MS {
                    shared.full.store(true, Ordering::Relaxed);
                    // Stop the microphone; keep what we have until told.
                    stream = None;
                }
            }
            Err(e) => {
                if stream.is_none() {
                    // Full, and everything the microphone sent is in: only
                    // being told what to do with it is left.
                    break matches!(stop.recv(), Ok(Stop::Keep));
                }
                if e == RecvTimeoutError::Disconnected {
                    // Returns at once from now on: don't spin.
                    std::thread::sleep(Duration::from_millis(30));
                }
                let mut error = shared.lock_error();
                if stream.is_some() && error.is_none() && last_sound.elapsed() > super::STALL {
                    *error =
                        Some("Recording stopped: the microphone stopped sending sound.".into());
                }
            }
        }
    };
    // Stop the device, then take what it had already delivered.
    drop(stream);
    if !keep {
        tracing::info!("voice message discarded");
        return;
    }
    let mut rest: Vec<f32> = Vec::new();
    while let Ok(chunk) = rx.try_recv() {
        rest.extend_from_slice(&chunk);
    }
    if !shared.full.load(Ordering::Relaxed)
        && failed.is_none()
        && let Err(e) = feed(&rest, &mut encoder, true)
    {
        failed = Some(e);
    }
    let out = match failed {
        Some(e) => Err(e),
        None => encoder.finish(),
    };
    let _ = result.send(out);
}

/// The stream config to ask for: the device's default, at 48 kHz if the device
/// can do it (no resampling then), mono if it can do that too.
fn pick_config(device: &cpal::Device) -> Result<(StreamConfig, SampleFormat)> {
    let default = device
        .default_input_config()
        .map_err(|e| anyhow!(mic_problem(&e)))?;
    let preferred = device.supported_input_configs().ok().and_then(|ranges| {
        ranges
            .filter(|r| r.min_sample_rate() <= super::RATE && super::RATE <= r.max_sample_rate())
            .filter(|r| r.sample_format() == default.sample_format())
            .min_by_key(|r| r.channels())
            .map(|r| r.with_sample_rate(super::RATE))
    });
    let chosen = preferred.unwrap_or(default);
    Ok((chosen.config(), chosen.sample_format()))
}

fn open_input(
    tx: SyncSender<Vec<f32>>,
    shared: Arc<Shared>,
) -> Result<(cpal::Stream, u32, String)> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .context("No microphone is available. Plug one in or check your sound settings.")?;
    let name = device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "microphone".into());
    let (config, format) = pick_config(&device)?;
    let rate = config.sample_rate;
    let channels = usize::from(config.channels).max(1);
    let err_shared = shared.clone();
    let mut reported = 0u32;
    let on_error = move |e: cpal::Error| {
        if !super::is_fatal(&e) {
            reported += 1;
            if reported <= 3 {
                tracing::warn!(error = %e, "microphone glitch");
            }
            return;
        }
        tracing::warn!(error = %e, "microphone error");
        *err_shared.lock_error() = Some(format!("Recording stopped. {}", mic_problem(&e)));
    };

    macro_rules! build {
        ($t:ty) => {
            device.build_input_stream(
                config,
                move |data: &[$t], _: &cpal::InputCallbackInfo| {
                    let _ = tx.try_send(to_mono(data, channels));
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
        other => bail!("the microphone uses an unsupported sample format ({other})"),
    }
    .map_err(|e| anyhow!(mic_problem(&e)))?;
    Ok((stream, rate, name))
}

impl Shared {
    fn lock_error(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.error.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// What to tell the user when the microphone cannot be used.
fn mic_problem(e: &cpal::Error) -> String {
    use cpal::ErrorKind as K;
    match e.kind() {
        K::DeviceNotAvailable | K::HostUnavailable => {
            "No microphone is available. Plug one in or check your sound settings.".into()
        }
        K::DeviceBusy => "The microphone is being used by another app.".into(),
        K::PermissionDenied => "This app is not allowed to use the microphone. \
             Allow it in your system's privacy settings, then try again."
            .into(),
        _ => format!("The microphone could not be used ({e})."),
    }
}

fn has_sound(samples: &[f32]) -> bool {
    samples.iter().any(|x| x.abs() > SOUND)
}

fn to_mono<T>(data: &[T], channels: usize) -> Vec<f32>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    if channels == 1 {
        return data.iter().map(|&s| f32::from_sample(s)).collect();
    }
    let k = 1.0 / channels as f32;
    data.chunks_exact(channels)
        .map(|f| f.iter().map(|&s| f32::from_sample(s)).sum::<f32>() * k)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_microphone_is_heard_and_a_muted_one_is_not() {
        // Quiet speech, below what the level meter shows.
        let quiet: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.03).sin() * 0.003).collect();
        assert_eq!(crate::audio::level(&quiet), 0.0);
        assert!(has_sound(&quiet));
        assert!(!has_sound(&[0.0; 4800]));
        assert!(!has_sound(&[1.0 / 32768.0; 4800]));
    }

    #[test]
    fn interleaved_input_becomes_mono() {
        assert_eq!(to_mono(&[0.5f32, -0.5, 1.0, 0.0], 2), vec![0.0, 0.5]);
        let m = to_mono(&[i16::MAX, 0], 1);
        assert!((m[0] - 1.0).abs() < 1e-3 && m[1] == 0.0);
        let m = to_mono(&[u16::MAX, 32_768], 1);
        assert!((m[0] - 1.0).abs() < 1e-3 && m[1].abs() < 1e-3);
    }
}
