//! Stickers: sending one, and loading the packs of the user's sticker tray
//! for the picker.

use super::encrypted::OutgoingFile;
use super::{Backend, Internal, media, read_head, send_retrying, wants_reload};
use crate::model::{
    AttachmentKind, AttachmentSummary, LIKE_STICKER_ID, Sticker, ThreadKey, UiEvent,
};
use crate::proto::stickers;

/// A downloaded sticker, ready to send to an encrypted chat.
fn sticker_file(path: std::path::PathBuf) -> anyhow::Result<OutgoingFile> {
    let found = media::detect(&path, &read_head(&path));
    if found.kind != AttachmentKind::Image {
        anyhow::bail!("it is not a picture");
    }
    let (width, height) = media::image_dimensions(&path).unwrap_or((0, 0));
    Ok(OutgoingFile {
        path,
        kind: AttachmentKind::Sticker,
        mime: found.mime,
        file_name: String::new(),
        width,
        height,
        duration_ms: 0,
    })
}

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
            return self.send_encrypted_sticker(thread, otid, &sticker, reply_to);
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

    /// Encrypted chats go over WhatsApp's protocol, where Messenger's sticker
    /// ids mean nothing: the sticker's picture is downloaded and sent as a
    /// sticker message (mautrix-meta `reuploadMediaToWhatsApp`).
    fn send_encrypted_sticker(
        &mut self,
        thread: ThreadKey,
        otid: String,
        sticker: &Sticker,
        reply_to: Option<String>,
    ) {
        let picture = AttachmentSummary::new(
            AttachmentKind::Sticker,
            sticker.label.clone(),
            Some(sticker.url.clone()).filter(|u| !u.is_empty()),
        );
        let media = self.media.clone();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let file = async {
                let path = media.fetch_for_forward(&picture, &otid).await?;
                let read = path.clone();
                tokio::task::spawn_blocking(move || sticker_file(read)).await?
            };
            let _ = tx.send(match file.await {
                Ok(file) => Internal::StickerReady {
                    thread,
                    otid,
                    file,
                    reply_to,
                },
                Err(e) => {
                    let e = format!("{e:#}");
                    tracing::warn!(thread, error = %e, "could not fetch a sticker to send");
                    Internal::SendDone {
                        thread,
                        otid,
                        result: Err(format!("Could not load the sticker: {e}")),
                    }
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_downloaded_sticker_is_sent_as_one_with_its_size() {
        let dir = std::env::temp_dir().join(format!("sticker-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = media::encode_png(&crate::model::PastedImage {
            width: 3,
            height: 2,
            rgba: vec![255; 24].into(),
        })
        .unwrap();
        let picture = dir.join("cat.png");
        std::fs::write(&picture, png).unwrap();
        let page = dir.join("page.png");
        std::fs::write(&page, "<html>expired</html>").unwrap();

        let file = sticker_file(picture).unwrap();
        assert_eq!(file.kind, AttachmentKind::Sticker);
        assert_eq!((file.mime, file.width, file.height), ("image/png", 3, 2));
        // An error page is not sent as a sticker, whatever it is called.
        let other = dir.join("page.html");
        std::fs::rename(&page, &other).unwrap();
        assert!(sticker_file(other).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
