//! Stickers in the composer: the Like button that stands in for Send when
//! the message box is empty, and the Stickers tab of the emoji picker (the
//! packs in the user's Messenger sticker tray, and the ones sent lately).

use std::collections::{HashMap, HashSet};

use egui::{Align2, Color32, FontId, Rect, RichText, Sense, Ui, vec2};

use super::{pictures, theme};
use crate::model::{LIKE_STICKER_ID, Sticker, StickerPack};

/// How many stickers sent lately are remembered.
pub(super) const RECENT_MAX: usize = 16;
const COLUMNS: usize = 4;

/// What the app knows of the sticker tray, loaded the first time the tab opens.
#[derive(Default)]
pub(super) struct Shelf {
    packs: Option<Result<Vec<StickerPack>, String>>,
    asked_packs: bool,
    stickers: HashMap<String, Result<Vec<Sticker>, String>>,
    asked: HashSet<String>,
}

/// Something the tab needs loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Need {
    Packs,
    Pack(String),
}

impl Shelf {
    pub(super) fn packs_loaded(&mut self, packs: Result<Vec<StickerPack>, String>) {
        self.packs = Some(packs);
    }

    /// A pack's stickers came; each remembers its pack.
    pub(super) fn pack_loaded(&mut self, id: String, stickers: Result<Vec<Sticker>, String>) {
        let stickers = stickers.map(|list| {
            list.into_iter()
                .map(|s| Sticker {
                    pack: id.clone(),
                    ..s
                })
                .collect()
        });
        self.stickers.insert(id, stickers);
    }

    /// `s` as its loaded pack has it now (a fresh `url`), if that pack is in.
    fn fresh(&self, s: &Sticker) -> Option<&Sticker> {
        match self.stickers.get(&s.pack) {
            Some(Ok(list)) => list.iter().find(|x| x.id == s.id),
            _ => None,
        }
    }

    /// The recent stickers with the fresh links of the packs loaded so far.
    fn recent_now(&self, recent: &[Sticker]) -> Vec<Sticker> {
        recent
            .iter()
            .map(|s| self.fresh(s).unwrap_or(s).clone())
            .collect()
    }

    /// Puts the fresh links of a loaded pack into the recent stickers (saved
    /// links expire). True if any changed.
    pub(super) fn refresh_recent(&self, recent: &mut [Sticker]) -> bool {
        let mut changed = false;
        for s in recent.iter_mut() {
            if let Some(f) = self.fresh(s)
                && f.url != s.url
            {
                s.url = f.url.clone();
                changed = true;
            }
        }
        changed
    }

    /// The picker was opened again: what failed to load is tried again.
    pub(super) fn retry_failed(&mut self) {
        if matches!(self.packs, Some(Err(_))) {
            self.packs = None;
            self.asked_packs = false;
        }
        let failed: Vec<String> = self
            .stickers
            .iter()
            .filter(|(_, s)| s.is_err())
            .map(|(id, _)| id.clone())
            .collect();
        for id in failed {
            self.stickers.remove(&id);
            self.asked.remove(&id);
        }
    }

    /// Note that `need` was asked for, so it is asked once.
    pub(super) fn asked(&mut self, need: &Need) {
        match need {
            Need::Packs => self.asked_packs = true,
            Need::Pack(id) => {
                self.asked.insert(id.clone());
            }
        }
    }

    /// Forget what was loaded (logged out).
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// What the tab needs to show pack `open` (`None`: the recent ones, whose
    /// packs are loaded again for fresh links).
    fn need(&self, open: Option<&str>, recent: &[Sticker]) -> Option<Need> {
        if self.packs.is_none() && !self.asked_packs {
            return Some(Need::Packs);
        }
        let wanted = |id: &str| {
            !id.is_empty() && !self.stickers.contains_key(id) && !self.asked.contains(id)
        };
        match open {
            Some(id) => wanted(id).then(|| Need::Pack(id.to_string())),
            None => recent
                .iter()
                .find(|s| wanted(&s.pack))
                .map(|s| Need::Pack(s.pack.clone())),
        }
    }
}

/// Messenger's Like.
pub(super) fn like() -> Sticker {
    Sticker {
        id: LIKE_STICKER_ID.to_string(),
        label: "Like".into(),
        url: String::new(),
        width: 0,
        height: 0,
        pack: String::new(),
    }
}

/// Put `sticker` first among the recent ones (Like is not kept: it has its
/// own button).
pub(super) fn remember(recent: &mut Vec<Sticker>, sticker: &Sticker) {
    if sticker.id == LIKE_STICKER_ID.to_string() || sticker.url.is_empty() {
        return;
    }
    recent.retain(|s| s.id != sticker.id);
    recent.insert(0, sticker.clone());
    recent.truncate(RECENT_MAX);
}

/// What the tab answered this frame.
#[derive(Default)]
pub(super) struct TabResult {
    pub picked: Option<Sticker>,
    pub need: Option<Need>,
}

/// The Stickers tab: a row of packs (Recent first), then the open pack's
/// stickers. `open` is the pack shown (`None`: Recent).
pub(super) fn tab(
    ui: &mut Ui,
    width: f32,
    height: f32,
    shelf: &Shelf,
    recent: &[Sticker],
    open: &mut Option<String>,
) -> TabResult {
    let p = theme::palette(ui.ctx());
    let mut result = TabResult {
        need: shelf.need(open.as_deref(), recent),
        ..Default::default()
    };
    // The packs, as chips that scroll sideways.
    egui::ScrollArea::horizontal()
        .id_salt("sticker_packs")
        .max_width(width)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.selectable_label(open.is_none(), "Recent").clicked() {
                    *open = None;
                }
                if let Some(Ok(packs)) = &shelf.packs {
                    for pack in packs {
                        let on = open.as_deref() == Some(pack.id.as_str());
                        if ui.selectable_label(on, &pack.name).clicked() {
                            *open = Some(pack.id.clone());
                        }
                    }
                }
            });
            // The scroll bar goes here, not over the names, where it takes
            // the clicks meant for them.
            ui.add_space(8.0);
        });
    let recent = shelf.recent_now(recent);
    let shown: Result<&[Sticker], &str> = match open.as_deref() {
        None => Ok(recent.as_slice()),
        Some(id) => match shelf.stickers.get(id) {
            Some(Ok(s)) => Ok(s.as_slice()),
            Some(Err(e)) => Err(e.as_str()),
            None => Err(""),
        },
    };
    let cell = width / COLUMNS as f32;
    egui::ScrollArea::vertical()
        .id_salt(("sticker_grid", open.clone()))
        .max_height(height)
        .min_scrolled_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let message = match (&shown, &shelf.packs) {
                (Err(""), _) => Some(String::new()),
                (Err(e), _) => Some((*e).to_string()),
                (Ok([]), Some(Err(e))) => Some(e.clone()),
                (Ok([]), _) if open.is_none() => {
                    Some("Stickers you send show up here. Pick a pack above.".into())
                }
                (Ok([]), _) => Some("This pack is empty.".into()),
                (Ok(_), _) => None,
            };
            if let Some(m) = message {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    if m.is_empty() {
                        ui.spinner();
                    } else {
                        ui.label(RichText::new(m).color(p.text_weak));
                    }
                });
                return;
            }
            let Ok(stickers) = shown else {
                return;
            };
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            for row in stickers.chunks(COLUMNS) {
                ui.horizontal(|ui| {
                    for s in row {
                        let (rect, resp) = ui.allocate_exact_size(vec2(cell, cell), Sense::click());
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        if resp.hovered() {
                            ui.painter()
                                .rect_filled(rect.shrink(2.0), 10.0, p.row_hover);
                        }
                        draw(ui, rect.shrink(8.0), s, p.text_weak);
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        let resp = if s.label.is_empty() {
                            resp
                        } else {
                            resp.on_hover_text(&s.label)
                        };
                        if resp.clicked() {
                            result.picked = Some(s.clone());
                        }
                    }
                });
            }
        });
    result
}

/// A sticker fitted in `rect`, or a placeholder while it loads.
fn draw(ui: &Ui, rect: Rect, sticker: &Sticker, weak: Color32) {
    match pictures::get(ui.ctx(), Some(&sticker.url)) {
        Some(pic) => {
            let scale = (rect.width() / pic.size.x).min(rect.height() / pic.size.y);
            let size = pic.size * scale;
            let r = Rect::from_center_size(rect.center(), size);
            ui.painter().image(
                pic.id,
                r,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "…",
                FontId::proportional(16.0),
                weak,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(id: &str) -> Sticker {
        Sticker {
            id: id.into(),
            label: String::new(),
            url: format!("https://x/{id}.png"),
            width: 0,
            height: 0,
            pack: "p".into(),
        }
    }

    #[test]
    fn recent_stickers_move_to_the_front_once_and_like_is_not_kept() {
        let mut recent = Vec::new();
        remember(&mut recent, &s("1"));
        remember(&mut recent, &s("2"));
        remember(&mut recent, &s("1"));
        remember(&mut recent, &like());
        let ids: Vec<_> = recent.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["1", "2"]);
        for i in 0..40 {
            remember(&mut recent, &s(&format!("{}", 100 + i)));
        }
        assert_eq!(recent.len(), RECENT_MAX);
    }

    #[test]
    fn the_tray_then_each_pack_is_asked_for_once() {
        let mut shelf = Shelf::default();
        assert_eq!(shelf.need(None, &[]), Some(Need::Packs));
        shelf.asked(&Need::Packs);
        assert_eq!(shelf.need(Some("9"), &[]), Some(Need::Pack("9".into())));
        shelf.asked(&Need::Pack("9".into()));
        assert_eq!(shelf.need(Some("9"), &[]), None);
        // A failure shows until the picker is opened again, then is retried.
        shelf.pack_loaded("9".into(), Err("x".into()));
        shelf.packs_loaded(Err("y".into()));
        assert_eq!(shelf.need(Some("9"), &[]), None);
        shelf.retry_failed();
        assert_eq!(shelf.need(Some("9"), &[]), Some(Need::Packs));
        shelf.asked(&Need::Packs);
        shelf.packs_loaded(Ok(Vec::new()));
        assert_eq!(shelf.need(Some("9"), &[]), Some(Need::Pack("9".into())));
    }

    #[test]
    fn recent_stickers_get_fresh_links_from_their_pack() {
        let mut shelf = Shelf::default();
        shelf.asked(&Need::Packs);
        let mut recent = vec![s("1"), s("2")];
        recent[1].pack = String::new(); // saved before packs were remembered
        // The Recent tab loads the first sticker's pack again.
        assert_eq!(shelf.need(None, &recent), Some(Need::Pack("p".into())));
        let mut fresh = s("1");
        fresh.url = "https://x/1.png?new".into();
        fresh.pack = String::new();
        shelf.pack_loaded("p".into(), Ok(vec![fresh]));
        assert_eq!(shelf.need(None, &recent), None);
        assert_eq!(shelf.recent_now(&recent)[0].url, "https://x/1.png?new");
        assert_eq!(shelf.recent_now(&recent)[0].pack, "p");
        assert!(shelf.refresh_recent(&mut recent));
        assert_eq!(recent[0].url, "https://x/1.png?new");
        assert_eq!(recent[1].url, "https://x/2.png");
        assert!(
            !shelf.refresh_recent(&mut recent),
            "no change the second time"
        );
    }
}
