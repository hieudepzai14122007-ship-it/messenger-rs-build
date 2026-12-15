//! Voice messages: recording from the microphone, Opus encoding, decoding what
//! others send, and playback. Inside the app all audio is mono at 48 kHz.

pub mod decode;
pub mod encode;
pub mod player;
pub mod recorder;
pub mod resample;

/// The app's internal sample rate (Opus's own).
pub const RATE: u32 = 48_000;

/// A stream that makes no progress for this long has stopped working.
const STALL: std::time::Duration = std::time::Duration::from_secs(6);

/// Errors after which a stream cannot go on. cpal reports others (glitches,
/// a failed query) and keeps the stream running, so those are only logged.
fn is_fatal(e: &cpal::Error) -> bool {
    use cpal::ErrorKind as K;
    matches!(
        e.kind(),
        K::DeviceNotAvailable | K::HostUnavailable | K::StreamInvalidated | K::PermissionDenied
    )
}

/// Loudness of a block of samples as 0..=1 on a -50..0 dBFS scale, the way people
/// hear it (an RMS of 0.003 is barely there, 0.3 is loud speech).
pub fn level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let rms = (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt();
    level_of_rms(rms)
}

pub fn level_of_rms(rms: f32) -> f32 {
    let db = 20.0 * rms.max(1e-6).log10();
    ((db + 50.0) / 50.0).clamp(0.0, 1.0)
}

/// `bars` loudness values (0..=1) spread over a whole clip, for drawing a waveform.
pub fn peaks(samples: &[i16], bars: usize) -> Vec<f32> {
    if bars == 0 {
        return Vec::new();
    }
    if samples.is_empty() {
        return vec![0.0; bars];
    }
    (0..bars)
        .map(|i| {
            let a = i * samples.len() / bars;
            let b = ((i + 1) * samples.len() / bars)
                .max(a + 1)
                .min(samples.len());
            let part = &samples[a..b];
            let ms = part
                .iter()
                .map(|&s| {
                    let x = s as f32 / 32768.0;
                    x * x
                })
                .sum::<f32>()
                / part.len() as f32;
            level_of_rms(ms.sqrt())
        })
        .collect()
}

/// At most `max` values (keeping the loudest of each group), for the upload's
/// waveform field.
pub fn downsample_levels(levels: &[f32], max: usize) -> Vec<f32> {
    if levels.len() <= max || max == 0 {
        return levels.to_vec();
    }
    (0..max)
        .map(|i| {
            let a = i * levels.len() / max;
            let b = ((i + 1) * levels.len() / max).max(a + 1);
            levels[a..b].iter().copied().fold(0.0, f32::max)
        })
        .collect()
}

pub fn to_i16(x: f32) -> i16 {
    (x.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_follow_loudness() {
        assert_eq!(level(&[]), 0.0);
        assert_eq!(level(&[0.0; 100]), 0.0);
        assert!((level(&[1.0; 100]) - 1.0).abs() < 1e-6);
        let quiet = level(&[0.01; 100]);
        let loud = level(&[0.3; 100]);
        assert!(quiet > 0.0 && quiet < loud && loud < 1.0);
    }

    #[test]
    fn peaks_cover_the_clip() {
        let mut s = vec![0i16; 1000];
        s[900..].fill(16_000);
        let p = peaks(&s, 10);
        assert_eq!(p.len(), 10);
        assert_eq!(p[0], 0.0);
        assert!(p[9] > 0.8);
        assert_eq!(peaks(&[], 4), vec![0.0; 4]);
        assert_eq!(peaks(&[1, 2], 5).len(), 5);
    }

    #[test]
    fn downsampled_levels_keep_peaks() {
        let v: Vec<f32> = (0..1000)
            .map(|i| if i == 500 { 1.0 } else { 0.1 })
            .collect();
        let d = downsample_levels(&v, 300);
        assert_eq!(d.len(), 300);
        assert!(d.contains(&1.0));
        assert_eq!(downsample_levels(&[0.5, 0.2], 300), vec![0.5, 0.2]);
    }
}

/// Records from the default microphone and plays the result on the default
/// speakers. Needs audio devices (on a headless machine, PulseAudio null sinks
/// work), so it only runs when asked: `cargo test -- --ignored record_then_play`.
#[cfg(test)]
mod device_tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    #[ignore = "needs a microphone and speakers"]
    fn record_then_play_on_the_default_devices() {
        let rec = recorder::Recording::start().expect("microphone");
        eprintln!("recording from {}", rec.device_name);
        let t = Instant::now();
        let mut max_level = 0f32;
        // Some devices take a moment to deliver their first samples.
        while rec.elapsed_ms() < 2000 {
            assert!(
                t.elapsed() < Duration::from_secs(10),
                "{} ms recorded",
                rec.elapsed_ms()
            );
            std::thread::sleep(Duration::from_millis(50));
            max_level = max_level.max(rec.level());
            assert!(rec.error().is_none(), "{:?}", rec.error());
        }
        let shown = rec.elapsed_ms();
        let clip = rec.finish().expect("clip");
        eprintln!(
            "recorded {} ms ({} shown), {} bytes, peak level {max_level:.2}",
            clip.duration_ms,
            shown,
            clip.ogg.len()
        );
        // Fake devices that read from files can run faster than real time.
        assert!(clip.duration_ms >= 1700, "{}", clip.duration_ms);
        assert!(max_level > 0.3);
        std::fs::write(
            concat!(env!("CARGO_MANIFEST_DIR"), "/target/recorded.ogg"),
            &clip.ogg,
        )
        .unwrap();

        let audio = decode::decode(&clip.ogg).unwrap();
        let key = crate::model::MediaSource::File("recorded.ogg".into());
        let mut player = player::Player::default();
        player.toggle(&key, &audio);
        let t = Instant::now();
        let mut paused_once = false;
        loop {
            std::thread::sleep(Duration::from_millis(50));
            if let Some(e) = player.take_error() {
                panic!("{e}");
            }
            let st = player.state(&key).unwrap();
            if !paused_once && st.position_ms > 500 && st.position_ms < st.duration_ms - 1000 {
                paused_once = true;
                player.toggle(&key, &audio);
                std::thread::sleep(Duration::from_millis(400));
                let held = player.state(&key).unwrap();
                eprintln!("paused at {st:?}, held {held:?}");
                assert!(!held.playing && !player.is_playing());
                assert!(held.position_ms.abs_diff(st.position_ms) < 300);
                player.toggle(&key, &audio);
                assert!(player.is_playing());
            }
            if !st.playing && t.elapsed() > Duration::from_millis(300) {
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(20), "{st:?}");
        }
        let end = player.state(&key).unwrap();
        eprintln!("played in {:?}, ended at {end:?}", t.elapsed());
        assert_eq!(end.position_ms, 0);
    }
}
