//! Stickers: sending one, and loading the packs of the user's sticker tray
//! for the picker.

use super::{Backend, Internal, send_retrying, wants_reload};
use crate::model::{LIKE_STICKER_ID, Sticker, ThreadKey, UiEvent};
use crate::proto::stickers;

/// Shown when a sticker other than Like is sent to an encrypted chat: those
/// go over WhatsApp's protocol, where Messenger's sticker ids mean nothing.
const NOT_IN_ENCRYPTED: &str = "Stickers can't be sent in encrypted chats yet.";

impl Backend {
    /// Send a sticker: shown at once, then sent. In an encrypted chat Like
    /// goes as a 👍, as messagix shows it there.
    pub(super) fn send_sticker(
        &mut self,
        thread: ThreadKey,
        otid: String,
        sticker: Sticker,
        reply_to: Option<String>,
    ) {
        let pending = self
            .mapper
            .pending_sticker(thread, &otid, &sticker, reply_to.as_deref());
        self.emit(UiEvent::MessagesUpserted {
            thread,
            messages: vec![pending],
        });
        let id = sticker.id.parse::<i64>().unwrap_or(0);
        if self.is_encrypted(thread) {
            if id == LIKE_STICKER_ID {
                return self.send_encrypted_text(thread, otid, "👍".into(), reply_to, Vec::new());
            }
            return self.on_internal(Internal::SendDone {
                thread,
                otid,
                result: Err(NOT_IN_ENCRYPTED.into()),
            });
        }
        let (Some(mut link), true) = (self.link(), id > 0) else {
            return self.on_internal(Internal::SendDone {
                thread,
                otid,
                result: Err("Not connected.".into()),
            });
        };
        let tx = self.internal_tx.clone();
        let from_requests = self.is_request(thread);
        tokio::spawn(async move {
            let (key, reply) = (&otid, reply_to.as_deref());
            let result = send_retrying(&mut link.live, |live| async move {
                live.client
                    .send_sticker(thread, key, id, reply, from_requests)
                    .await
            })
            .await
            .map_err(|e| format!("{e:#}"));
            if let Err(e) = &result {
                tracing::warn!(thread, error = %e, "sticker send failed");
            }
            let _ = tx.send(Internal::SendDone {
                thread,
                otid,
                result,
            });
        });
    }

    /// The packs in the user's sticker tray, for the picker.
    pub(super) fn load_sticker_packs(&mut self) {
        let Some(http) = self.http().cloned() else {
            return self.emit(UiEvent::StickerPacks(Err("Not connected.".into())));
        };
        let (ui, ctx) = (self.ui.clone(), self.ctx.clone());
        let reload = self.session.as_ref().map(|s| s.reload.clone());
        tokio::spawn(async move {
            let result = stickers::fetch_tray(&http).await.map_err(|e| {
                tracing::warn!(error = format!("{e:#}"), "could not load the sticker tray");
                if let Some(reload) = reload.filter(|_| wants_reload(&e)) {
                    reload.ask();
                }
                "Could not load your stickers.".to_string()
            });
            let _ = ui.send(UiEvent::StickerPacks(result));
            ctx.request_repaint();
        });
    }

    /// The stickers in one pack of the tray.
    pub(super) fn load_sticker_pack(&mut self, id: String) {
        let Some(http) = self.http().cloned() else {
            return self.emit(UiEvent::StickerPackLoaded {
                id,
                stickers: Err("Not connected.".into()),
            });
        };
        let (ui, ctx) = (self.ui.clone(), self.ctx.clone());
        let reload = self.session.as_ref().map(|s| s.reload.clone());
        tokio::spawn(async move {
            let result = stickers::fetch_pack(&http, &id).await.map_err(|e| {
                tracing::warn!(error = format!("{e:#}"), "could not load a sticker pack");
                if let Some(reload) = reload.filter(|_| wants_reload(&e)) {
                    reload.ask();
                }
                "Could not load these stickers.".to_string()
            });
            let _ = ui.send(UiEvent::StickerPackLoaded {
                id,
                stickers: result,
            });
            ctx.request_repaint();
        });
    }
}
