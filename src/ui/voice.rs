//! Voice messages in the UI: recording from the composer, the player shown in
//! messages, and a small cache of decoded clips fed by `LoadAudio` / `AudioLoaded`.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Sense, Stroke, pos2, vec2};

use super::{fonts, theme};
use crate::audio::player::{PlayState, Player};
use crate::audio::recorder::Recording;
use crate::model::{AttachmentKind, AttachmentSummary, DecodedAudio, MediaSource, ThreadKey};

/// Decoded audio kept in memory (48 kHz mono i16) before the least recently used
/// clips are dropped (their waveforms stay).
const BUDGET_SAMPLES: usize = 48_000 * 60 * 6;
/// Loudness values kept per clip for drawing it.
const PEAKS: usize = 120;
/// The backend always answers; this is a safety net.
const LOAD_TIMEOUT: Duration = Duration::from_secs(90);
/// Height of the player shown in a message.
pub const TILE_HEIGHT: f32 = 44.0;
const TILE_MAX_WIDTH: f32 = 260.0;
/// How often the screen is redrawn while something plays or records.
const TICK: Duration = Duration::from_millis(50);

enum ClipState {
    Loading(Instant),
    Ready {
        /// `None` once dropped to save memory; loaded again to play.
        audio: Option<DecodedAudio>,
        peaks: Arc<[f32]>,
        duration_ms: i64,
    },
    Failed(String),
}

struct Clip {
    state: ClipState,
    last_used: u64,
}

pub enum Lookup {
    Loading,
    Ready { peaks: Arc<[f32]>, duration_ms: i64 },
    Failed(String),
}

/// A voice message being recorded in a chat.
pub struct Rec {
    pub thread: ThreadKey,
    rec: Recording,
    /// Recent loudness values, newest last, for the live meter.
    levels: VecDeque<f32>,
    last_level_at: Instant,
}

impl Rec {
    pub fn elapsed_ms(&self) -> i64 {
        self.rec.elapsed_ms()
    }
}

#[derive(Default)]
pub struct Voice {
    clips: HashMap<MediaSource, Clip>,
    frame: u64,
    samples: usize,
    requests: Vec<MediaSource>,
    player: Player,
    play_when_loaded: Option<MediaSource>,
    pub recording: Option<Rec>,
}

pub enum RecEnd {
    Send(crate::model::VoiceClip),
    Problem(String),
}

/// Where a voice message's sound is: the file we are sending, or its link.
pub fn audio_source(a: &AttachmentSummary) -> Option<MediaSource> {
    if a.kind != AttachmentKind::Audio {
        return None;
    }
    if let Some(p) = &a.local_path {
        return Some(MediaSource::File(p.clone()));
    }
    a.url.clone().map(MediaSource::Url)
}

/// Shown as a player rather than a file chip.
pub fn is_voice(a: &AttachmentSummary) -> bool {
    audio_source(a).is_some()
}

pub fn tile_size(max_w: f32) -> egui::Vec2 {
    vec2(TILE_MAX_WIDTH.min(max_w).max(160.0), TILE_HEIGHT)
}

/// "0:07", "12:45", "1:02:03".
pub fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl Voice {
    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// Sources to ask the backend for after this frame.
    pub fn take_requests(&mut self) -> Vec<MediaSource> {
        std::mem::take(&mut self.requests)
    }

    /// Something is playing or recording: keep redrawing at a calm pace.
    pub fn wants_repaint(&self) -> Option<Duration> {
        (self.player.is_playing() || self.recording.is_some()).then_some(TICK)
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.player.take_error()
    }

    /// Log out: stop everything and forget the clips.
    pub fn reset(&mut self) {
        self.player.stop();
        if let Some(r) = self.recording.take() {
            r.rec.cancel();
        }
        self.clips.clear();
        self.samples = 0;
        self.play_when_loaded = None;
    }

    fn request(&mut self, source: &MediaSource) {
        self.requests.push(source.clone());
        self.clips.insert(
            source.clone(),
            Clip {
                state: ClipState::Loading(Instant::now()),
                last_used: self.frame,
            },
        );
    }

    /// The waveform and length of a clip, asking the backend for it the first time.
    pub fn lookup(&mut self, source: &MediaSource) -> Lookup {
        let timed_out = matches!(
            self.clips.get(source),
            Some(Clip { state: ClipState::Loading(at), .. }) if at.elapsed() > LOAD_TIMEOUT
        );
        if timed_out {
            self.clips.get_mut(source).expect("checked").state =
                ClipState::Failed("timed out".into());
        }
        if !self.clips.contains_key(source) {
            self.request(source);
        }
        let clip = self.clips.get_mut(source).expect("just inserted");
        clip.last_used = self.frame;
        match &clip.state {
            ClipState::Loading(_) => Lookup::Loading,
            ClipState::Ready {
                peaks, duration_ms, ..
            } => Lookup::Ready {
                peaks: peaks.clone(),
                duration_ms: *duration_ms,
            },
            ClipState::Failed(e) => Lookup::Failed(e.clone()),
        }
    }

    /// The backend answered a `LoadAudio`.
    pub fn loaded(&mut self, source: MediaSource, result: Result<DecodedAudio, String>) {
        let state = match result {
            Ok(audio) => {
                self.samples += audio.samples.len();
                ClipState::Ready {
                    peaks: crate::audio::peaks(&audio.samples, PEAKS).into(),
                    duration_ms: audio.duration_ms(),
                    audio: Some(audio),
                }
            }
            Err(e) => {
                if self.play_when_loaded.as_ref() == Some(&source) {
                    self.play_when_loaded = None;
                }
                ClipState::Failed(e)
            }
        };
        if let Some(old) = self.clips.insert(
            source.clone(),
            Clip {
                state,
                last_used: self.frame,
            },
        ) && let ClipState::Ready { audio: Some(a), .. } = old.state
        {
            self.samples -= a.samples.len();
        }
        if self.play_when_loaded.as_ref() == Some(&source) {
            self.play_when_loaded = None;
            self.toggle(&source);
        }
        self.evict(&source);
    }

    /// Drop the least recently used decoded audio over the budget (never `keep`).
    fn evict(&mut self, keep: &MediaSource) {
        while self.samples > BUDGET_SAMPLES {
            let oldest = self
                .clips
                .iter()
                .filter(|(k, c)| {
                    *k != keep && matches!(c.state, ClipState::Ready { audio: Some(_), .. })
                })
                .min_by_key(|(_, c)| c.last_used)
                .map(|(k, _)| k.clone());
            let Some(k) = oldest else { break };
            if let Some(Clip {
                state: ClipState::Ready { audio, .. },
                ..
            }) = self.clips.get_mut(&k)
                && let Some(a) = audio.take()
            {
                self.samples -= a.samples.len();
            }
        }
    }

    fn audio(&self, source: &MediaSource) -> Option<DecodedAudio> {
        match &self.clips.get(source)?.state {
            ClipState::Ready { audio, .. } => audio.clone(),
            _ => None,
        }
    }

    /// Play or pause a clip, loading it first if needed.
    pub fn toggle(&mut self, source: &MediaSource) {
        if let Some(audio) = self.audio(source) {
            self.player.toggle(source, &audio);
            return;
        }
        // Not in memory (dropped, failed or still loading): play once it is.
        // Not the source: its link can hold the key of an encrypted file.
        tracing::debug!("audio not in memory yet, playing once loaded");
        if !matches!(
            self.clips.get(source).map(|c| &c.state),
            Some(ClipState::Loading(_))
        ) {
            self.request(source);
        }
        self.player.stop();
        self.play_when_loaded = Some(source.clone());
    }

    /// Jump to `frac` of a clip and play from there.
    pub fn seek(&mut self, source: &MediaSource, frac: f32) {
        let Some(audio) = self.audio(source) else {
            return self.toggle(source);
        };
        self.player.seek(source, &audio, frac);
        if !self.player.state(source).is_some_and(|s| s.playing) {
            self.player.toggle(source, &audio);
        }
    }

    pub fn state(&mut self, source: &MediaSource) -> Option<PlayState> {
        self.player.state(source)
    }

    fn waiting_to_play(&self, source: &MediaSource) -> bool {
        self.play_when_loaded.as_ref() == Some(source)
    }

    /// Start recording in `thread`. Playback stops so it is not recorded too.
    pub fn start_recording(&mut self, thread: ThreadKey) -> Result<(), String> {
        if let Some(r) = self.recording.take() {
            r.rec.cancel();
        }
        self.player.stop();
        self.play_when_loaded = None;
        let rec = Recording::start().map_err(|e| format!("{e:#}"))?;
        tracing::info!(device = %rec.device_name, "recording a voice message");
        self.recording = Some(Rec {
            thread,
            rec,
            levels: VecDeque::new(),
            last_level_at: Instant::now(),
        });
        Ok(())
    }

    pub fn recording_in(&self, thread: ThreadKey) -> bool {
        self.recording.as_ref().is_some_and(|r| r.thread == thread)
    }

    pub fn cancel_recording(&mut self) {
        if let Some(r) = self.recording.take() {
            r.rec.cancel();
        }
    }

    /// Stop recording and return the clip to send, or why there is none.
    pub fn finish_recording(&mut self) -> Option<RecEnd> {
        let r = self.recording.take()?;
        if r.rec.elapsed_ms() < crate::audio::recorder::MIN_DURATION_MS {
            r.rec.cancel();
            return Some(RecEnd::Problem(
                "Too short to send. Record a little longer.".into(),
            ));
        }
        Some(match r.rec.finish() {
            Ok(clip) => RecEnd::Send(clip),
            Err(e) => RecEnd::Problem(format!("{e:#}")),
        })
    }

    /// Called every frame while recording: what should happen to it now.
    pub fn poll_recording(&mut self) -> Option<RecEnd> {
        let r = self.recording.as_mut()?;
        if let Some(e) = r.rec.error() {
            self.cancel_recording();
            return Some(RecEnd::Problem(e));
        }
        if r.last_level_at.elapsed() >= Duration::from_millis(60) {
            r.last_level_at = Instant::now();
            r.levels.push_back(r.rec.level());
            if r.levels.len() > 200 {
                r.levels.pop_front();
            }
        }
        if r.rec.is_full() {
            return self.finish_recording();
        }
        None
    }
}

/// What the recording bar asks for.
pub enum BarAction {
    None,
    Cancel,
    Send,
}

/// The composer while recording: cancel, a timer and live meter, and send.
pub fn recording_bar(ui: &mut egui::Ui, voice: &Voice, height: f32) -> BarAction {
    let p = theme::palette(ui.ctx());
    let Some(r) = &voice.recording else {
        return BarAction::None;
    };
    let mut action = BarAction::None;
    ui.horizontal(|ui| {
        ui.set_min_height(height);
        let gap = ui.spacing().item_spacing.x;
        let cancel = round_button(ui, p.field_bg, "Discard (Esc)");
        cross(ui.painter(), cancel.rect.center(), 10.0, p.accent);
        if cancel.clicked() {
            action = BarAction::Cancel;
        }

        let send_size = vec2(68.0, 36.0);
        let width = (ui.available_width() - send_size.x - gap).max(80.0);
        let (bar, _) = ui.allocate_exact_size(vec2(width, 36.0), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(bar, CornerRadius::same(18), p.accent);
        // Red dot that pulses once a second, then the time.
        let t = ui.input(|i| i.time);
        let pulse = 0.65 + 0.35 * (t * std::f64::consts::TAU).cos().abs() as f32;
        let dot = pos2(bar.left() + 18.0, bar.center().y);
        painter.circle_filled(dot, 7.0, Color32::WHITE);
        painter.circle_filled(dot, 4.5, p.error.gamma_multiply(pulse));
        let time = painter.text(
            pos2(dot.x + 14.0, bar.center().y),
            Align2::LEFT_CENTER,
            clock(r.elapsed_ms()),
            FontId::new(14.0, fonts::bold()),
            p.on_accent,
        );
        // Live meter: newest on the right.
        let left = time.right() + 14.0;
        let right = bar.right() - 16.0;
        let step = 4.0;
        let n = ((right - left) / step).max(0.0) as usize;
        for (i, level) in r.levels.iter().rev().take(n).enumerate() {
            let x = right - i as f32 * step - 1.25;
            let h = 3.0 + level * 22.0;
            painter.line_segment(
                [
                    pos2(x, bar.center().y - h / 2.0),
                    pos2(x, bar.center().y + h / 2.0),
                ],
                Stroke::new(2.5, p.on_accent),
            );
        }
        if r.levels.len() < n {
            // Not heard yet: a dotted line.
            for i in r.levels.len()..n {
                let x = right - i as f32 * step - 1.25;
                painter.circle_filled(
                    pos2(x, bar.center().y),
                    1.2,
                    p.on_accent.gamma_multiply(0.6),
                );
            }
        }

        let send = egui::Button::new(
            egui::RichText::new("Send")
                .font(FontId::new(14.0, fonts::bold()))
                .color(p.on_accent),
        )
        .fill(p.accent)
        .corner_radius(CornerRadius::same(18))
        .min_size(send_size);
        if ui.add(send).on_hover_text("Send (Enter)").clicked() {
            action = BarAction::Send;
        }
    });
    // Keys belong to the recording unless a text field (the search box) has focus.
    if ui.memory(|m| m.focused().is_none()) {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            action = BarAction::Cancel;
        } else if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            action = BarAction::Send;
        }
    }
    action
}

/// A 36 px round button with nothing on it; the caller paints the icon.
pub fn round_button(ui: &mut egui::Ui, fill: Color32, hint: &str) -> egui::Response {
    let button = egui::Button::new("")
        .fill(fill)
        .corner_radius(CornerRadius::same(18))
        .min_size(vec2(36.0, 36.0));
    ui.add(button)
        .on_hover_text(hint)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn cross(painter: &egui::Painter, c: Pos2, size: f32, color: Color32) {
    let h = size / 2.0;
    let s = Stroke::new(2.0, color);
    painter.line_segment([c + vec2(-h, -h), c + vec2(h, h)], s);
    painter.line_segment([c + vec2(-h, h), c + vec2(h, -h)], s);
}

/// A microphone, `size` points tall.
pub fn mic_icon(painter: &egui::Painter, c: Pos2, size: f32, color: Color32) {
    let w = size * 0.42;
    let head = Rect::from_min_size(pos2(c.x - w / 2.0, c.y - size / 2.0), vec2(w, size * 0.62));
    painter.rect_filled(head, w / 2.0, color);
    let stroke = Stroke::new(size * 0.1, color);
    // The cradle: a U around the bottom of the head.
    let r = size * 0.34;
    let center = pos2(c.x, head.bottom() - w / 2.0);
    let points: Vec<Pos2> = (0..=12)
        .map(|i| {
            let a = std::f32::consts::PI * i as f32 / 12.0;
            pos2(center.x + r * a.cos(), center.y + r * a.sin())
        })
        .collect();
    painter.add(egui::Shape::line(points, stroke));
    let stem_top = center.y + r;
    let bottom = c.y + size / 2.0;
    painter.line_segment([pos2(c.x, stem_top), pos2(c.x, bottom)], stroke);
    painter.line_segment(
        [
            pos2(c.x - size * 0.22, bottom),
            pos2(c.x + size * 0.22, bottom),
        ],
        stroke,
    );
}

fn play_icon(painter: &egui::Painter, c: Pos2, size: f32, color: Color32) {
    let h = size / 2.0;
    painter.add(egui::Shape::convex_polygon(
        vec![
            pos2(c.x - h * 0.7, c.y - h),
            pos2(c.x + h, c.y),
            pos2(c.x - h * 0.7, c.y + h),
        ],
        color,
        Stroke::NONE,
    ));
}

fn pause_icon(painter: &egui::Painter, c: Pos2, size: f32, color: Color32) {
    let h = size / 2.0;
    let w = size * 0.3;
    for dx in [-h * 0.55, h * 0.55] {
        painter.rect_filled(
            Rect::from_center_size(pos2(c.x + dx, c.y), vec2(w, size)),
            1.5,
            color,
        );
    }
}

/// How a voice message tile looks besides its sound.
pub struct TileLook {
    pub outgoing: bool,
    /// Sending or failed: drawn faded.
    pub faded: bool,
}

/// A voice message: play/pause, the waveform (click to jump) and the time.
pub fn tile(
    ui: &mut egui::Ui,
    rect: Rect,
    id: Id,
    a: &AttachmentSummary,
    look: TileLook,
    voice: &mut Voice,
) {
    let p = theme::palette(ui.ctx());
    let Some(source) = audio_source(a) else {
        return;
    };
    let lookup = voice.lookup(&source);
    let state = voice.state(&source);
    let waiting = voice.waiting_to_play(&source);
    let (fill, fg) = if look.outgoing {
        (p.bubble_out, p.bubble_out_text)
    } else {
        (p.bubble_in, p.bubble_in_text)
    };
    let fill = if look.faded {
        fill.gamma_multiply(0.6)
    } else {
        fill
    };
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter().clone();
    painter.rect_filled(rect, CornerRadius::same(18), fill);

    let duration_ms = match &lookup {
        Lookup::Ready { duration_ms, .. } if *duration_ms > 0 => *duration_ms,
        _ => a.duration_ms,
    };
    let position_ms = state.map_or(0, |s| s.position_ms);
    let playing = state.is_some_and(|s| s.playing);

    // Play / pause button.
    let button =
        Rect::from_center_size(pos2(rect.left() + 22.0, rect.center().y), vec2(28.0, 28.0));
    let b = ui.interact(button, id.with("play"), Sense::click());
    painter.circle_filled(button.center(), 14.0, fg);
    let failed = matches!(lookup, Lookup::Failed(_));
    if waiting {
        ui.put(
            Rect::from_center_size(button.center(), vec2(16.0, 16.0)),
            egui::Spinner::new().size(16.0).color(fill),
        );
    } else if failed {
        painter.text(
            button.center(),
            Align2::CENTER_CENTER,
            "!",
            FontId::new(14.0, fonts::bold()),
            fill,
        );
    } else if playing {
        pause_icon(&painter, button.center(), 11.0, fill);
    } else {
        play_icon(&painter, button.center() + vec2(1.0, 0.0), 12.0, fill);
    }
    let hint = match (&lookup, playing) {
        (Lookup::Failed(e), _) => format!("Couldn't load ({e}). Click to try again"),
        (_, true) => "Pause".to_string(),
        _ => "Play".to_string(),
    };
    let b = b
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    if b.clicked() {
        voice.toggle(&source);
    }

    // Time on the right: where we are while playing, the length otherwise.
    let shown = if state.is_some() && (playing || position_ms > 0) {
        position_ms
    } else {
        duration_ms
    };
    let time = painter.text(
        pos2(rect.right() - 14.0, rect.center().y),
        Align2::RIGHT_CENTER,
        clock(shown),
        FontId::new(12.5, fonts::bold()),
        fg,
    );

    // Waveform.
    let wave = Rect::from_min_max(
        pos2(button.right() + 10.0, rect.top() + 6.0),
        pos2(time.left() - 10.0, rect.bottom() - 6.0),
    );
    let step = 4.0;
    let n = (wave.width() / step).floor().max(1.0) as usize;
    let played = if duration_ms > 0 && state.is_some() {
        (position_ms as f32 / duration_ms as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let peaks = match &lookup {
        Lookup::Ready { peaks, .. } => Some(crate::audio::downsample_levels(peaks, n)),
        _ => None,
    };
    for i in 0..n {
        let x = wave.left() + i as f32 * step + 1.25;
        let done = (i as f32 + 0.5) / n as f32 <= played;
        let color = if done { fg } else { fg.gamma_multiply(0.45) };
        match &peaks {
            Some(peaks) => {
                let level = peaks.get(i * peaks.len() / n).copied().unwrap_or(0.0);
                let h = (3.0 + level.powf(1.5) * (wave.height() - 3.0)).min(wave.height());
                painter.line_segment(
                    [
                        pos2(x, wave.center().y - h / 2.0),
                        pos2(x, wave.center().y + h / 2.0),
                    ],
                    Stroke::new(2.5, color),
                );
            }
            None => {
                painter.circle_filled(pos2(x, wave.center().y), 1.3, color);
            }
        }
    }
    let w = ui.interact(wave, id.with("wave"), Sense::click());
    if peaks.is_some() {
        let w = w
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Click to play from here");
        if w.clicked()
            && let Some(pos) = w.interact_pointer_pos()
        {
            voice.seek(&source, (pos.x - wave.left()) / wave.width());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_formats() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(7_900), "0:07");
        assert_eq!(clock(754_000), "12:34");
        assert_eq!(clock(3_723_000), "1:02:03");
        assert_eq!(clock(-5), "0:00");
    }

    #[test]
    fn only_playable_audio_is_a_voice_tile() {
        let mut a = AttachmentSummary::new(AttachmentKind::Audio, "Voice message", None);
        assert!(!is_voice(&a));
        a.url = Some("https://cdn/a.mp4".into());
        assert_eq!(
            audio_source(&a),
            Some(MediaSource::Url("https://cdn/a.mp4".into()))
        );
        a.local_path = Some("/tmp/v.ogg".into());
        assert_eq!(
            audio_source(&a),
            Some(MediaSource::File("/tmp/v.ogg".into()))
        );
        let f = AttachmentSummary::new(AttachmentKind::File, "a.pdf", Some("https://x".into()));
        assert!(!is_voice(&f));
    }

    fn clip(seconds: usize) -> DecodedAudio {
        DecodedAudio {
            samples: vec![1000i16; 48_000 * seconds].into(),
        }
    }

    #[test]
    fn cache_loads_once_and_drops_old_audio_but_keeps_waveforms() {
        let mut v = Voice::default();
        let a = MediaSource::Url("https://cdn/a".into());
        assert!(matches!(v.lookup(&a), Lookup::Loading));
        assert!(matches!(v.lookup(&a), Lookup::Loading));
        assert_eq!(v.take_requests(), vec![a.clone()]);
        v.loaded(a.clone(), Ok(clip(200)));
        assert!(matches!(
            v.lookup(&a),
            Lookup::Ready {
                duration_ms: 200_000,
                ..
            }
        ));
        v.begin_frame();
        let b = MediaSource::Url("https://cdn/b".into());
        v.lookup(&b);
        v.loaded(b.clone(), Ok(clip(200)));
        // Over the budget: the older clip lets go of its sound, not its waveform.
        assert!(v.audio(&a).is_none());
        assert!(v.audio(&b).is_some());
        assert!(matches!(v.lookup(&a), Lookup::Ready { .. }));
        assert_eq!(v.samples, 48_000 * 200);
        v.loaded(MediaSource::Url("x".into()), Err("404".into()));
        assert!(matches!(
            v.lookup(&MediaSource::Url("x".into())),
            Lookup::Failed(_)
        ));
    }

    #[test]
    fn playing_a_clip_that_is_not_loaded_waits_for_it() {
        let mut v = Voice::default();
        let a = MediaSource::Url("https://cdn/a".into());
        v.toggle(&a);
        assert!(v.waiting_to_play(&a));
        assert_eq!(v.take_requests(), vec![a.clone()]);
        v.loaded(a.clone(), Err("gone".into()));
        assert!(!v.waiting_to_play(&a));
        // Trying again asks again.
        v.toggle(&a);
        assert_eq!(v.take_requests(), vec![a.clone()]);
    }
}
