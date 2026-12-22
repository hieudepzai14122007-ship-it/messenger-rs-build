//! Protocol client: one logged-in session on the DGW socket.
//!
//! Flow (as in mautrix-meta's `client.go` / `socket.go`, AGPL-3.0):
//! page config -> socket connect -> first time only: initial thread fetch ->
//! sync databases 1, 2, 95, 104 over persistent streams -> live tables arrive on
//! those streams. Every table (sync, live or task response) is forwarded as a
//! `ClientEvent::Table`; turning tables into chats and messages is the backend's job.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use tokio::sync::{mpsc, oneshot};

use super::dgw::{DgwError, PersistentStream, Socket, StreamInit};
use super::lightspeed::parse_publish_payload;
use super::socket::{
    AcceptMessageRequestTask, AddParticipantsTask, Counters, CreateGroupTask, CreatePollTask,
    CreateThreadTask, CreateWhatsAppThreadTask, DeleteMessageMeOnlyTask, DeleteMessageTask,
    DeleteThreadTask, EditMessageTask, FetchMessagesTask, FetchThreadsTask, GetContactsFullTask,
    IssuedTask, LS_TYPE_STATELESS, LS_TYPE_TASKS, MentionData, MuteCallsFromThreadTask,
    MuteThreadTask, PollPointQueryTask, PublishResponse, RemoveParticipantTask, RenameThreadTask,
    SearchUserTask, SendMessageTask, SendReactionTask, SetThreadImageTask, SetUserBlockStatusTask,
    TOP_OF_INBOX_TS, Task, TaskBatch, ThreadMarkReadTask, UpdateAdminTask, UpdatePollTask,
    UpdatePresenceTask, encode_ls_request, epoch_id, now_ms, stateless_task,
};
use super::sync::{
    KeyStore, MINIMAL_FB_SYNC, SYNC_STATUS_RESYNC, SyncBlock, SyncState, ThreadRange,
    should_recurse,
};
use super::table::{LsInsertSearchResult, LsTable};
use crate::model::ThreadKey;

/// How long to wait for the answer to a database sync step.
const SYNC_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

/// MX `ErrFatalSocketSyncError`: connected, but the inbox did not sync. Trying
/// again with the same sync state fails the same way until the page is loaded again.
#[derive(Debug, thiserror::Error)]
#[error("syncing the inbox (database 1)")]
pub struct InboxSyncFailed;

/// Values from the messages page that the socket session needs.
#[derive(Debug, Clone, Default)]
pub struct ClientConfig {
    pub app_id: String,
    /// LS schema version (`version_id`).
    pub version_id: i64,
    pub parent_thread_keys: Vec<i64>,
}

#[derive(Debug)]
pub enum ClientEvent {
    /// Data from the server: sync results, live updates or task responses.
    Table(Box<LsTable>),
    /// The socket is connected and the databases are synced.
    Connected { reconnect: bool },
}

/// Read the sync cursor rows out of a table (V4 rows win, as in MX).
pub fn sync_blocks(t: &LsTable) -> Vec<SyncBlock> {
    if !t.ls_execute_first_block_for_sync_transaction_v4.is_empty() {
        return t
            .ls_execute_first_block_for_sync_transaction_v4
            .iter()
            .map(|b| SyncBlock {
                database_id: b.database_id,
                current_cursor: b.current_cursor.clone(),
                next_cursor: b.next_cursor.clone(),
                current_seq_id: b.current_seq_id,
                sync_status: i64::from(b.sync_status),
                send_sync_params: b.send_sync_params,
                sync_channel: b.sync_channel,
            })
            .collect();
    }
    t.ls_execute_first_block_for_sync_transaction
        .iter()
        .map(|b| SyncBlock {
            database_id: b.database_id,
            current_cursor: b.current_cursor.clone(),
            next_cursor: b.next_cursor.clone(),
            current_seq_id: 0,
            sync_status: i64::from(b.sync_status),
            send_sync_params: b.send_sync_params,
            sync_channel: b.sync_channel,
        })
        .collect()
}

pub fn thread_ranges(t: &LsTable) -> Vec<ThreadRange> {
    t.ls_upsert_sync_group_threads_range
        .iter()
        .map(|r| ThreadRange {
            sync_group: r.sync_group,
            parent_thread_key: r.parent_thread_key,
            min_last_activity_ms: r.min_last_activity_timestamp_ms,
            has_more_before: r.has_more_before,
            min_thread_key: r.min_thread_key,
        })
        .collect()
}

/// Apply the page's embedded sync data to a fresh sync state (MX setupConfigs).
/// Returns false when the page had no sync data and the databases must start from
/// sync params instead.
pub fn apply_page_sync(state: &mut SyncState, page: &LsTable) -> bool {
    if page
        .ls_execute_finally_block_for_sync_transaction
        .is_empty()
    {
        return false;
    }
    state.apply_ranges(&thread_ranges(page));
    state.apply_blocks(&sync_blocks(page));
    true
}

/// Parent thread keys listed by the page (threadsRangesQuery rows).
pub fn parent_thread_keys(page: &LsTable) -> Vec<i64> {
    page.ls_threads_ranges_query
        .iter()
        .map(|r| r.parent_thread_key)
        .collect()
}

/// A task that answers with no row of its own: fail only on an explicit error.
fn task_outcome(resp: &LsTable) -> Result<()> {
    if let Some(f) = resp.ls_handle_failed_task.first() {
        bail!("not done: {}", f.message);
    }
    if let Some(e) = resp.ls_issue_new_error.first() {
        let why = if e.error_message.is_empty() {
            &e.error_title
        } else {
            &e.error_message
        };
        bail!("refused by Messenger: {why}");
    }
    Ok(())
}

/// The key of a group just made (MX `CreateGroup`): Messenger swaps the
/// key we asked with (`thread_id`) for the real one.
pub fn create_group_outcome(resp: &LsTable, asked: ThreadKey) -> Result<ThreadKey> {
    if let Some(e) = resp.ls_issue_new_error.first() {
        let why = [&e.error_message, &e.error_title]
            .into_iter()
            .find(|m| !m.is_empty())
            .map_or("unknown error creating group", |m| m.as_str());
        bail!("{why}");
    }
    let Some(r) = resp.ls_replace_optimistic_thread.first() else {
        bail!("no optimistic replace thread in response");
    };
    if r.thread_key1 != asked {
        bail!(
            "unexpected thread key in response: {} != {asked}",
            r.thread_key1
        );
    }
    Ok(r.thread_key2)
}

/// Whether a block or unblock went through (MX `HandleMatrixBlockUser`: a
/// `LSResetUserBlockStatus` for the person that is not a success is a refusal).
pub fn block_outcome(resp: &LsTable, user: i64) -> Result<()> {
    if resp
        .ls_reset_user_block_status
        .iter()
        .any(|r| r.contact_id == user && !r.success)
    {
        bail!("block status update was rejected by server");
    }
    Ok(())
}

/// Outcome of a send: the server's message id, or why it failed.
pub fn send_outcome(resp: &LsTable, otid: &str) -> Result<String> {
    if let Some(r) = resp
        .ls_replace_optimsitic_message
        .iter()
        .find(|r| r.offline_threading_id == otid)
    {
        return Ok(r.message_id.clone());
    }
    if let Some(f) = resp.ls_mark_optimistic_message_failed.first() {
        bail!("rejected by Messenger: {}", f.message);
    }
    if let Some(f) = resp.ls_handle_failed_task.first() {
        bail!("not confirmed: {}", f.message);
    }
    bail!("the server did not confirm the message")
}

#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

struct Inner {
    socket: Socket,
    cfg: ClientConfig,
    counters: Counters,
    sync: Mutex<SyncState>,
    waiters: Mutex<HashMap<u16, oneshot::Sender<PublishResponse>>>,
    streams: Mutex<HashMap<i64, PersistentStream>>,
    events: mpsc::UnboundedSender<ClientEvent>,
    frames: mpsc::UnboundedSender<Vec<u8>>,
    synced_once: AtomicBool,
    /// Sending a message also marks its chat read.
    read_on_send: AtomicBool,
}

impl Client {
    /// Must be called inside a tokio runtime: starts the frame pump.
    pub fn new(
        socket: Socket,
        cfg: ClientConfig,
        sync: SyncState,
        events: mpsc::UnboundedSender<ClientEvent>,
    ) -> Self {
        let (frames, mut frames_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let inner = Arc::new(Inner {
            socket,
            cfg,
            counters: Counters::default(),
            sync: Mutex::new(sync),
            waiters: Mutex::new(HashMap::new()),
            streams: Mutex::new(HashMap::new()),
            events,
            frames,
            synced_once: AtomicBool::new(false),
            read_on_send: AtomicBool::new(true),
        });
        let weak = Arc::downgrade(&inner);
        tokio::spawn(async move {
            while let Some(frame) = frames_rx.recv().await {
                let Some(inner) = weak.upgrade() else { break };
                Client { inner }.handle_frame(&frame);
            }
        });
        Self { inner }
    }

    pub fn socket(&self) -> &Socket {
        &self.inner.socket
    }

    /// Connect the socket and bring every database up to date (MX Connect + onSocketConnect).
    pub async fn connect(&self) -> Result<()> {
        self.inner.waiters.lock().unwrap().clear();
        self.inner.streams.lock().unwrap().clear();
        self.inner
            .socket
            .connect()
            .await
            .map_err(|e| anyhow!(e))
            .context("connecting to the chat gateway")?;
        let reconnect = self.inner.synced_once.load(Ordering::Relaxed);
        if !reconnect {
            self.initial_thread_fetch()
                .await
                .context("fetching the chat list")?;
        }
        self.ensure_synced(&MINIMAL_FB_SYNC).await?;
        self.inner.synced_once.store(true, Ordering::Relaxed);
        let _ = self.inner.events.send(ClientEvent::Connected { reconnect });
        Ok(())
    }

    async fn initial_thread_fetch(&self) -> Result<()> {
        let mut ptks = self.inner.cfg.parent_thread_keys.clone();
        if !ptks.contains(&-1) {
            ptks.push(-1);
        }
        let (cursor1, ks1) = {
            let s = self.inner.sync.lock().unwrap();
            (s.cursor(1), s.key_store(1).cloned())
        };
        let mut tasks = Vec::new();
        for ptk in ptks {
            tasks.push(fetch_threads(
                ptk,
                0,
                TOP_OF_INBOX_TS,
                Some(cursor1.clone()),
                1,
            ));
            tasks.push(fetch_threads(ptk, 0, TOP_OF_INBOX_TS, None, 95));
        }
        if let Some(k) = ks1
            && k != KeyStore::default()
        {
            tasks.push(fetch_threads(
                k.parent_thread_key,
                k.min_thread_key,
                k.min_last_activity_ms,
                Some(cursor1),
                1,
            ));
            tasks.push(fetch_threads(
                k.parent_thread_key,
                k.min_thread_key,
                k.min_last_activity_ms,
                None,
                95,
            ));
        }
        let mut batch = TaskBatch::new(&self.inner.counters);
        for t in &tasks {
            batch.add(t);
        }
        let table = self
            .request(batch.finish(self.inner.cfg.version_id))
            .await?;
        // The answer holds the first page of the chat list.
        let _ = self.inner.events.send(ClientEvent::Table(Box::new(table)));
        Ok(())
    }

    /// Sync several databases in parallel. Only a failure of database 1 is fatal.
    async fn ensure_synced(&self, dbs: &[i64]) -> Result<()> {
        let jobs = dbs.iter().map(|&db| {
            let c = self.clone();
            async move { (db, c.sync_database(db, None).await) }
        });
        for (db, res) in futures_util::future::join_all(jobs).await {
            match res {
                Ok(()) => tracing::debug!(db, "database synced"),
                Err(e) if db == 1 => return Err(e.context(InboxSyncFailed)),
                Err(e) => tracing::warn!(db, error = %e, "database sync failed"),
            }
        }
        Ok(())
    }

    /// Page a database until it is caught up (MX recursivelySyncSocketData, as a loop).
    /// `start`: resume from this state instead of the stored one (live resync).
    async fn sync_database(&self, db: i64, start: Option<super::sync::DbState>) -> Result<()> {
        let mut state = match start {
            Some(s) => s,
            None => self
                .inner
                .sync
                .lock()
                .unwrap()
                .db(db)
                .cloned()
                .ok_or_else(|| anyhow!("unknown database {db}"))?,
        };
        let mut stream = self.inner.streams.lock().unwrap().get(&db).cloned();
        loop {
            let prev_cursor = state.last_applied_cursor.clone().unwrap_or_default();
            let (payload, kind) =
                self.inner
                    .sync
                    .lock()
                    .unwrap()
                    .query(db, &state, self.inner.cfg.version_id);
            tracing::trace!(db, payload = %payload, "database query");
            let (req, request_id) =
                encode_ls_request(&self.inner.counters, &self.inner.cfg.app_id, &payload, kind);
            let (tx, rx) = oneshot::channel();
            self.inner.waiters.lock().unwrap().insert(request_id, tx);

            match &stream {
                None => {
                    let s = self
                        .inner
                        .socket
                        .establish_stream(StreamInit {
                            parameters: serde_json::Value::Null,
                            init_payload: req,
                            log_name: format!("db {db}"),
                            frames: self.inner.frames.clone(),
                            on_close: None,
                        })
                        .await
                        .map_err(|e| anyhow!(e))
                        .context("opening a sync stream")?;
                    self.inner.streams.lock().unwrap().insert(db, s.clone());
                    stream = Some(s);
                }
                Some(s) => s
                    .send_data(req)
                    .await
                    .map_err(|e| anyhow!(e))
                    .context("sending a sync query")?,
            }

            let answer = tokio::select! {
                biased;
                answer = tokio::time::timeout(SYNC_RESPONSE_TIMEOUT, rx) => answer,
                // No answer can come any more; the reason may be a refused session.
                reason = self.inner.socket.closed() => {
                    self.inner.waiters.lock().unwrap().remove(&request_id);
                    return Err(anyhow!(reason).context("waiting for the sync response"));
                }
            };
            let resp = match answer {
                Ok(Ok(r)) => r,
                Ok(Err(_)) => bail!("sync response not received (connection reset)"),
                Err(_) => {
                    self.inner.waiters.lock().unwrap().remove(&request_id);
                    bail!("timed out waiting for the sync response");
                }
            };
            let table =
                parse_publish_payload(&resp.payload, &resp.sp).context("decoding sync data")?;
            if !table.ls_handle_sync_failure.is_empty() {
                tracing::warn!(
                    db,
                    n = table.ls_handle_sync_failure.len(),
                    "server reported sync failures"
                );
            }
            let blocks = sync_blocks(&table);
            let ranges = thread_ranges(&table);
            let Some(block) = blocks.first().cloned() else {
                tracing::warn!(db, "sync response had no transaction");
                self.emit_table(table);
                return Ok(());
            };
            let next = {
                let mut s = self.inner.sync.lock().unwrap();
                let next = s.next_step(db, &prev_cursor, &block);
                if next.is_some() {
                    s.apply_ranges(&ranges);
                    s.apply_blocks(&blocks);
                }
                next
            };
            // The table also carries data (threads, messages): hand it over. The
            // backend's post-processing (`after_table`) stores cursors as well.
            self.emit_table(table);
            match next {
                Some(n) => state = n,
                None => return Ok(()),
            }
        }
    }

    fn emit_table(&self, table: LsTable) {
        self.after_table(&table);
        let _ = self.inner.events.send(ClientEvent::Table(Box::new(table)));
    }

    /// MX PostHandlePublishResponse: keep cursors and chat list paging current.
    fn after_table(&self, table: &LsTable) {
        let blocks = sync_blocks(table);
        let ranges = thread_ranges(table);
        if blocks.is_empty() && ranges.is_empty() {
            return;
        }
        let mut s = self.inner.sync.lock().unwrap();
        s.apply_ranges(&ranges);
        s.apply_blocks(&blocks);
    }

    fn handle_frame(&self, frame: &[u8]) {
        let resp = match PublishResponse::parse_frame(frame) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, len = frame.len(), "unreadable frame");
                return;
            }
        };
        let waiter = u16::try_from(resp.request_id)
            .ok()
            .and_then(|id| self.inner.waiters.lock().unwrap().remove(&id));
        if let Some(w) = waiter {
            let _ = w.send(resp);
            return;
        }
        let table = match parse_publish_payload(&resp.payload, &resp.sp) {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(error = %e, "failed to decode a live update");
                return;
            }
        };
        self.live_resyncs(&table);
        self.emit_table(table);
    }

    /// The server can ask for a database to be resynced on a live connection.
    fn live_resyncs(&self, table: &LsTable) {
        for b in sync_blocks(table) {
            if b.sync_status != SYNC_STATUS_RESYNC || !should_recurse(b.database_id) {
                continue;
            }
            tracing::debug!(db = b.database_id, "server asked for a resync");
            let start = super::sync::DbState {
                send_sync_params: b.send_sync_params,
                last_applied_cursor: Some(b.next_cursor.clone()),
                current_seq_id: b.current_seq_id,
                sync_channel: b.sync_channel,
            };
            let c = self.clone();
            tokio::spawn(async move {
                if let Err(e) = c.sync_database(b.database_id, Some(start)).await {
                    tracing::warn!(db = b.database_id, error = %e, "resync failed");
                }
            });
        }
    }

    /// Send a task batch payload and decode the answer (MX makeLSRequest type 3 + Parse).
    async fn request(&self, payload: String) -> Result<LsTable> {
        tracing::trace!(payload = %payload, "task request");
        let (req, _) = encode_ls_request(
            &self.inner.counters,
            &self.inner.cfg.app_id,
            &payload,
            LS_TYPE_TASKS,
        );
        let raw = self
            .inner
            .socket
            .one_off(req, false)
            .await
            .map_err(|e| anyhow!(e))?;
        let resp = PublishResponse::parse_frame(&raw).context("reading the task response")?;
        let table =
            parse_publish_payload(&resp.payload, &resp.sp).context("decoding the task response")?;
        self.after_table(&table);
        Ok(table)
    }

    /// Run tasks in one batch. The response table is also forwarded as an event.
    pub async fn execute(&self, tasks: &[&(dyn ErasedTask + Sync)]) -> Result<LsTable> {
        let mut batch = TaskBatch::new(&self.inner.counters);
        for t in tasks {
            t.add_to(&mut batch);
        }
        let table = self
            .request(batch.finish(self.inner.cfg.version_id))
            .await?;
        let _ = self
            .inner
            .events
            .send(ClientEvent::Table(Box::new(table.clone())));
        Ok(table)
    }

    /// Send a text message, maybe as a reply; returns the server message id.
    pub async fn send_text(
        &self,
        thread: ThreadKey,
        otid: &str,
        text: &str,
        reply_to: Option<&str>,
        mentions: Option<MentionData>,
        from_requests: bool,
    ) -> Result<String> {
        let otid_num: i64 = otid.parse().context("bad otid")?;
        let mut task = SendMessageTask::text(thread, otid_num, text)
            .replying_to(reply_to)
            .sent_from_requests(from_requests);
        task.mention_data = mentions;
        self.send_message(task, otid).await
    }

    /// Send a sticker, maybe as a reply; returns the message id.
    pub async fn send_sticker(
        &self,
        thread: ThreadKey,
        otid: &str,
        sticker_id: i64,
        reply_to: Option<&str>,
        from_requests: bool,
    ) -> Result<String> {
        let otid_num: i64 = otid.parse().context("bad otid")?;
        let task = SendMessageTask::sticker(thread, otid_num, sticker_id)
            .replying_to(reply_to)
            .sent_from_requests(from_requests);
        self.send_message(task, otid).await
    }

    /// Send uploaded media (ids from `HttpClient::upload_media`), maybe as a reply;
    /// returns the message id.
    pub async fn send_media(
        &self,
        thread: ThreadKey,
        otid: &str,
        fbids: Vec<i64>,
        reply_to: Option<&str>,
        from_requests: bool,
    ) -> Result<String> {
        let otid_num: i64 = otid.parse().context("bad otid")?;
        let task = SendMessageTask::media(thread, otid_num, fbids)
            .replying_to(reply_to)
            .sent_from_requests(from_requests);
        self.send_message(task, otid).await
    }

    /// React to a message as `me`; an empty `emoji` removes our reaction.
    pub async fn react(
        &self,
        thread: ThreadKey,
        message_id: &str,
        me: i64,
        emoji: &str,
    ) -> Result<()> {
        let resp = self
            .execute(&[&SendReactionTask::new(thread, message_id, me, emoji)])
            .await?;
        task_outcome(&resp)
    }

    /// Unsend one of our messages for everyone.
    pub async fn unsend(&self, message_id: &str) -> Result<()> {
        let resp = self
            .execute(&[&DeleteMessageTask {
                message_id: message_id.to_string(),
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Change the text of one of our messages. The answer carries the edit as the
    /// server stored it (also applied from the forwarded table). Messenger sometimes
    /// answers with the old text and sends the real result a moment later (see MX
    /// `HandleMatrixEdit`), so only an explicit error counts as a failure here.
    pub async fn edit(&self, message_id: &str, text: &str) -> Result<()> {
        let resp = self
            .execute(&[&EditMessageTask {
                message_id: message_id.to_string(),
                text: text.to_string(),
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Tell the chat we are typing (or stopped). Stateless: no answer to wait for.
    pub async fn set_typing(
        &self,
        thread: ThreadKey,
        thread_type: i64,
        is_group: bool,
        typing: bool,
    ) -> Result<()> {
        let task = UpdatePresenceTask {
            thread_key: thread,
            is_group_thread: i64::from(is_group),
            is_typing: i64::from(typing),
            attribution: 0,
            sync_group: 1,
            thread_type,
        };
        let payload = stateless_task(&task, self.inner.cfg.version_id);
        let (req, _) = encode_ls_request(
            &self.inner.counters,
            &self.inner.cfg.app_id,
            &payload,
            LS_TYPE_STATELESS,
        );
        self.inner
            .socket
            .one_off(req, true)
            .await
            .map_err(|e| anyhow!(e))?;
        Ok(())
    }

    /// Whether sending a message also marks its chat read, which the others
    /// see as "Seen" (on unless turned off).
    pub fn set_read_on_send(&self, on: bool) {
        self.inner.read_on_send.store(on, Ordering::Relaxed);
    }

    /// MX ToMeta: the message task plus a read receipt for the thread.
    async fn send_message(&self, send: SendMessageTask, otid: &str) -> Result<String> {
        let thread = send.thread_id;
        let read = ThreadMarkReadTask {
            thread_id: thread,
            last_read_watermark_ts: now_ms(),
            sync_group: 1,
        };
        let resp = if self.inner.read_on_send.load(Ordering::Relaxed) {
            self.execute(&[&send, &read]).await?
        } else {
            self.execute(&[&send]).await?
        };
        send_outcome(&resp, otid)
    }

    /// Ask for messages older than a reference message. With no reference (empty
    /// thread), loads the thread instead. Results arrive as tables.
    pub async fn fetch_messages(
        &self,
        thread: ThreadKey,
        before: Option<(i64, String)>,
    ) -> Result<LsTable> {
        match before {
            Some((ts, id)) => {
                let t = FetchMessagesTask {
                    thread_key: thread,
                    direction: 0,
                    reference_timestamp_ms: ts,
                    reference_message_id: id,
                    sync_group: 1,
                    cursor: self.inner.sync.lock().unwrap().cursor(1),
                };
                self.execute(&[&t]).await
            }
            None => self.execute(&[&CreateThreadTask::new(thread)]).await,
        }
    }

    /// Ask for the contact rows of these people (the answer is applied like
    /// any other table).
    pub async fn fetch_contacts(&self, ids: &[i64]) -> Result<()> {
        let tasks: Vec<GetContactsFullTask> = ids
            .iter()
            .map(|&contact_id| GetContactsFullTask { contact_id })
            .collect();
        let refs: Vec<&(dyn ErasedTask + Sync)> = tasks
            .iter()
            .map(|t| t as &(dyn ErasedTask + Sync))
            .collect();
        self.execute(&refs).await?;
        Ok(())
    }

    pub async fn mark_read(&self, thread: ThreadKey, ts: i64) -> Result<()> {
        self.execute(&[&ThreadMarkReadTask {
            thread_id: thread,
            last_read_watermark_ts: ts,
            sync_group: 1,
        }])
        .await?;
        Ok(())
    }

    /// Mute a chat until `until_ms` (-1: until unmuted, 0: unmute), its calls
    /// too, as MX's `HandleMute` does. An encrypted chat is named by its
    /// Facebook key, in sync group 95.
    pub async fn mute(&self, thread: ThreadKey, sync_group: i64, until_ms: i64) -> Result<()> {
        let mute = MuteThreadTask {
            thread_key: thread,
            mailbox_type: 0,
            mute_expire_time_ms: until_ms,
            sync_group,
        };
        let calls = MuteCallsFromThreadTask {
            thread_key: thread,
            mailbox_type: 0,
            mute_calls_expire_time_ms: until_ms,
            request_id: uuid::Uuid::new_v4().to_string(),
            sync_group,
        };
        let resp = self.execute(&[&mute, &calls]).await?;
        task_outcome(&resp)
    }

    /// Accept a message request (MX `HandleMatrixAcceptMessageRequest`).
    pub async fn accept_request(&self, thread: ThreadKey, sync_group: i64) -> Result<()> {
        let resp = self
            .execute(&[&AcceptMessageRequestTask {
                thread_key: thread,
                sync_group,
                ig_folder: None,
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Rename a group (MX `HandleMatrixRoomName`).
    pub async fn rename_thread(&self, thread: ThreadKey, name: &str) -> Result<()> {
        let resp = self
            .execute(&[&RenameThreadTask {
                thread_key: thread,
                thread_name: name.to_string(),
                sync_group: 1,
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Add people to a group (MX `HandleMatrixMembership`, invite).
    pub async fn add_participants(&self, thread: ThreadKey, people: &[i64]) -> Result<()> {
        let resp = self
            .execute(&[&AddParticipantsTask {
                thread_key: thread,
                contact_ids: people.to_vec(),
                sync_group: 1,
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Remove someone from a group, or ourselves to leave it (MX
    /// `HandleMatrixMembership`, kick and leave).
    pub async fn remove_participant(&self, thread: ThreadKey, user: i64) -> Result<()> {
        let resp = self
            .execute(&[&RemoveParticipantTask {
                thread_id: thread,
                contact_id: user,
                sync_group: 1,
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Change a group's photo to an uploaded one; 0 removes it (MX
    /// `HandleMatrixRoomAvatar`).
    pub async fn set_thread_image(&self, thread: ThreadKey, image_id: i64) -> Result<()> {
        let resp = self
            .execute(&[&SetThreadImageTask {
                thread_key: thread,
                image_id,
                sync_group: 1,
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Make someone an admin of a group, or no longer one (messagix
    /// `UpdateAdminTask`).
    pub async fn set_admin(&self, thread: ThreadKey, user: i64, admin: bool) -> Result<()> {
        let resp = self
            .execute(&[&UpdateAdminTask {
                thread_key: thread,
                contact_id: user,
                is_admin: i64::from(admin),
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Make a group with these people (MX `CreateGroup`): its key.
    pub async fn create_group(&self, people: &[i64]) -> Result<ThreadKey> {
        let task = CreateGroupTask::new(people.to_vec());
        let asked = task.send_payload.thread_id;
        let resp = self.execute(&[&task]).await?;
        create_group_outcome(&resp, asked)
    }

    /// Delete a message for ourselves only (messagix `DeleteMessageMeOnlyTask`).
    pub async fn delete_for_me(&self, thread: ThreadKey, message_id: &str) -> Result<()> {
        let resp = self
            .execute(&[&DeleteMessageMeOnlyTask {
                thread_key: thread,
                message_id: message_id.to_string(),
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Block or unblock someone (MX `HandleMatrixBlockUser`).
    pub async fn set_blocked(&self, user: i64, blocked: bool) -> Result<()> {
        let resp = self
            .execute(&[&SetUserBlockStatusTask {
                blockee_id: user,
                request_id: uuid::Uuid::new_v4().to_string(),
                is_messenger_note_block: false,
                user_block_action: i64::from(blocked),
            }])
            .await?;
        block_outcome(&resp, user)
    }

    /// Start a poll (MX `PollStartToMeta`).
    pub async fn create_poll(
        &self,
        thread: ThreadKey,
        question: &str,
        options: &[String],
    ) -> Result<()> {
        let resp = self
            .execute(&[&CreatePollTask {
                question_text: question.to_string(),
                thread_key: thread,
                options: options.to_vec(),
                sync_group: 1,
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Vote: the options picked (MX `PollVoteToMeta`: sorted, no repeats).
    pub async fn vote_poll(&self, thread: ThreadKey, poll: i64, picked: &[i64]) -> Result<()> {
        let mut picked = picked.to_vec();
        picked.sort_unstable();
        picked.dedup();
        let resp = self
            .execute(&[&UpdatePollTask {
                thread_key: thread,
                poll_id: poll,
                added_options: Vec::new(),
                selected_options: picked,
                sync_group: 1,
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Ask for a poll's options and votes (MX `requestPoll`); they come back
    /// through the sync.
    pub async fn fetch_poll(&self, thread: ThreadKey, poll: i64) -> Result<()> {
        let resp = self
            .execute(&[&PollPointQueryTask {
                thread_key: thread,
                poll_id: poll,
                sync_group: 1,
                is_cm_poll: 0,
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Delete a chat (MX `HandleMatrixDeleteChat`).
    pub async fn delete_thread(&self, thread: ThreadKey, sync_group: i64) -> Result<()> {
        let resp = self
            .execute(&[&DeleteThreadTask {
                thread_key: thread,
                remove_type: 0,
                sync_group,
            }])
            .await?;
        task_outcome(&resp)
    }

    /// Search people by name (MX `SearchUsers`): the primary search answers,
    /// a secondary copy goes out alongside and its answer is not used.
    pub async fn search_people(&self, query: &str) -> Result<Vec<LsInsertSearchResult>> {
        let primary = SearchUserTask::people(query);
        let mut secondary = primary.clone();
        secondary.secondary = true;
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            if let Err(e) = me.execute(&[&secondary]).await {
                tracing::debug!(error = %e, "secondary search failed");
            }
        });
        let resp = self.execute(&[&primary]).await?;
        task_outcome(&resp)?;
        Ok(resp.ls_insert_search_result)
    }

    /// Start a one-to-one chat with `user` (MX `ResolveIdentifier`): load the
    /// Facebook chat, then, with `encrypted`, create the encrypted one and run
    /// the tasks its answer issues.
    pub async fn start_chat(&self, user: i64, encrypted: bool) -> Result<()> {
        if let Err(e) = self.execute(&[&CreateThreadTask::new(user)]).await {
            tracing::debug!(error = %e, "loading the new chat failed");
        }
        if !encrypted {
            return Ok(());
        }
        let resp = self
            .execute(&[&CreateWhatsAppThreadTask {
                wa_jid: user,
                offline_thread_key: epoch_id(),
                thread_type: 15,
                folder_type: 0,
                bump_timestamp_ms: now_ms(),
                tam_thread_subtype: 0,
            }])
            .await?;
        task_outcome(&resp)?;
        let issued: Vec<IssuedTask> = resp
            .ls_issue_new_task
            .iter()
            .filter_map(|t| {
                let (payload, queue) = t.create();
                IssuedTask::new(t.get_label(), queue.to_string(), payload)
            })
            .collect();
        if issued.is_empty() {
            return Ok(());
        }
        let refs: Vec<&(dyn ErasedTask + Sync)> = issued
            .iter()
            .map(|t| t as &(dyn ErasedTask + Sync))
            .collect();
        let resp = self.execute(&refs).await?;
        task_outcome(&resp)
    }

    /// Next page of the chat list. Returns false when there is nothing more.
    pub async fn fetch_more_threads(&self, sync_group: i64) -> Result<bool> {
        let (ks, cursor) = {
            let s = self.inner.sync.lock().unwrap();
            (s.key_store(sync_group).cloned(), s.cursor(sync_group))
        };
        let Some(k) = ks.filter(|k| k.has_more_before) else {
            return Ok(false);
        };
        let t = fetch_threads(
            k.parent_thread_key,
            k.min_thread_key,
            k.min_last_activity_ms,
            Some(cursor),
            sync_group,
        );
        self.execute(&[&t]).await?;
        Ok(true)
    }

    /// Close for good: this client cannot connect again (see [`Self::drop_connection`]).
    pub async fn disconnect(&self) {
        self.inner.socket.disconnect().await;
    }

    /// Close what a failed `connect` left open, so `connect` can be called
    /// again. Returns why that connection ended.
    pub async fn drop_connection(&self) -> DgwError {
        self.inner.socket.force_reconnect();
        self.inner.socket.closed().await
    }
}

fn fetch_threads(
    ptk: i64,
    ref_key: i64,
    ref_ts: i64,
    cursor: Option<String>,
    sync_group: i64,
) -> FetchThreadsTask {
    FetchThreadsTask {
        is_after: 0,
        parent_thread_key: ptk,
        reference_thread_key: ref_key,
        reference_activity_timestamp: ref_ts,
        additional_pages_to_fetch: 0,
        // MX passes GetCursor() (a string, "" when unknown) for group 1 and nil for 95.
        cursor,
        messaging_tag: None,
        sync_group,
    }
}

/// Object-safe wrapper so tasks of different types can go in one batch.
pub trait ErasedTask {
    fn add_to(&self, batch: &mut TaskBatch<'_>);
}

impl<T: Task + Sync> ErasedTask for T {
    fn add_to(&self, batch: &mut TaskBatch<'_>) {
        batch.add(self);
    }
}

#[cfg(test)]
mod tests {
    //! One full session against a fake gateway on 127.0.0.1: connect, initial chat list
    //! fetch, database sync with paging, send a message, then a live message pushed by
    //! the server on the inbox stream.

    use std::sync::Mutex as StdMutex;

    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use tokio::net::TcpListener;
    use tokio::time::timeout;
    use tokio_tungstenite::tungstenite::Message;

    use super::*;
    use crate::proto::dgw::{DataFrame, Frame, FrameType, SocketOptions, encode_frames};

    const WAIT: Duration = Duration::from_secs(10);
    const THREAD: i64 = 100100;

    /// What the fake gateway was asked for.
    #[derive(Debug, Clone, PartialEq)]
    enum Seen {
        Tasks(Vec<i64>),
        /// A SendMessage task with attachments: (send_type, attachment_fbids).
        Media(i64, Vec<i64>),
        Db {
            db: i64,
            kind: u64,
            cursor: Option<String>,
        },
    }

    fn n(v: i64) -> Value {
        json!([19, v.to_string()])
    }

    fn undef() -> Value {
        json!([9])
    }

    /// A stored procedure call; `args` are placed at their index, the rest are undefined.
    fn call(name: &str, len: usize, args: &[(usize, Value)]) -> Value {
        let mut v = vec![json!(5), json!(name)];
        let mut a = vec![undef(); len];
        for (i, x) in args {
            a[*i] = x.clone();
        }
        v.extend(a);
        Value::Array(v)
    }

    /// A PublishResponse frame payload holding the calls.
    fn publish(request_id: Option<u64>, calls: Vec<Value>) -> Vec<u8> {
        let sp: Vec<String> = calls
            .iter()
            .map(|c| c[1].as_str().unwrap().to_owned())
            .collect();
        let mut step = vec![json!(1)];
        step.extend(calls);
        let payload = json!({"name": null, "step": step}).to_string();
        let mut v = json!({"payload": payload, "sp": sp});
        if let Some(id) = request_id {
            v["request_id"] = json!(id);
        }
        v.to_string().into_bytes()
    }

    fn sync_block(db: i64, current: &str, next: &str, send_params: bool, channel: i64) -> Value {
        call(
            "executeFirstBlockForSyncTransaction",
            10,
            &[
                (0, n(db)),
                (1, n(5)),
                (2, json!(current)),
                (3, json!(next)),
                (4, n(0)),
                (5, json!(send_params)),
                (6, n(0)),
                (8, n(channel)),
            ],
        )
    }

    fn insert_message(text: &str, ts: i64, id: &str, otid: &str, sender: i64) -> Value {
        call(
            "insertMessage",
            60,
            &[
                (0, json!(text)),
                (3, n(THREAD)),
                (5, n(ts)),
                (8, json!(id)),
                (9, json!(otid)),
                (10, n(sender)),
                (17, json!(false)),
            ],
        )
    }

    /// Answer one LS request the way Messenger would.
    fn answer(req: &Value, seen: &StdMutex<Vec<Seen>>) -> Vec<u8> {
        let rid = req["request_id"].as_u64().unwrap();
        let kind = req["type"].as_u64().unwrap();
        let payload: Value = serde_json::from_str(req["payload"].as_str().unwrap()).unwrap();
        if kind == 3 {
            let tasks = payload["tasks"].as_array().unwrap();
            let labels: Vec<i64> = tasks
                .iter()
                .map(|t| t["label"].as_str().unwrap().parse().unwrap())
                .collect();
            seen.lock().unwrap().push(Seen::Tasks(labels.clone()));
            let mut calls = Vec::new();
            for (t, label) in tasks.iter().zip(&labels) {
                let body: Value = serde_json::from_str(t["payload"].as_str().unwrap()).unwrap();
                match label {
                    145 => {
                        calls.push(call(
                            "deleteThenInsertThread",
                            60,
                            &[
                                (0, n(1_700_000_000_000)),
                                (1, n(1_700_000_000_000)),
                                (2, json!("Bob: hi")),
                                (3, json!("Test group")),
                                (7, n(THREAD)),
                                (9, n(2)),
                            ],
                        ));
                        calls.push(call(
                            "verifyContactRowExists",
                            30,
                            &[
                                (0, n(200)),
                                (1, n(1)),
                                (2, json!("")),
                                (3, json!("Bob Example")),
                            ],
                        ));
                    }
                    46 => {
                        let otid = body["otid"].as_str().unwrap();
                        if let Some(ids) = body["attachment_fbids"].as_array() {
                            seen.lock().unwrap().push(Seen::Media(
                                body["send_type"].as_i64().unwrap(),
                                ids.iter().map(|i| i.as_i64().unwrap()).collect(),
                            ));
                        }
                        calls.push(call(
                            "replaceOptimsiticMessage",
                            2,
                            &[(0, json!(otid)), (1, json!("mid.$test1"))],
                        ));
                    }
                    _ => {}
                }
            }
            return publish(Some(rid), calls);
        }
        let db = payload["database"].as_i64().unwrap();
        let cursor = payload["last_applied_cursor"].as_str().map(str::to_owned);
        seen.lock().unwrap().push(Seen::Db {
            db,
            kind,
            cursor: cursor.clone(),
        });
        let block = match (db, cursor.as_deref()) {
            // First inbox page: there is more ("n1"); the second page is caught up.
            (1, None | Some("")) => sync_block(1, "", "n1", false, 1),
            (1, Some(c)) => sync_block(1, c, c, false, 1),
            (db, _) => sync_block(db, "c", "c", false, 0),
        };
        publish(Some(rid), vec![block])
    }

    /// Decode a client message; a zero-length establish parameter block is valid here.
    fn decode(mut raw: &[u8]) -> Vec<Frame> {
        let mut frames = Vec::new();
        while !raw.is_empty() {
            if raw.len() >= 6 && raw[0] == FrameType::ESTAB_STREAM.0 && raw[3..6] == [0, 0, 0] {
                frames.push(Frame::EstablishStream {
                    stream_id: u16::from_le_bytes([raw[1], raw[2]]),
                    parameters: Vec::new(),
                });
                raw = &raw[6..];
                continue;
            }
            let (f, rest) = Frame::decode(raw).expect("client sent a malformed frame");
            frames.push(f);
            raw = rest;
        }
        frames
    }

    fn data(stream_id: u16, payload: Vec<u8>) -> Frame {
        Frame::Data(DataFrame {
            stream_id,
            payload,
            requires_ack: false,
            ack_id: 0,
            content_type: None,
        })
    }

    struct Gateway {
        url: String,
        seen: Arc<StdMutex<Vec<Seen>>>,
        /// Push a payload on the inbox (database 1) stream.
        push: mpsc::UnboundedSender<Vec<u8>>,
    }

    async fn gateway() -> Gateway {
        gateway_closing(0).await
    }

    /// Closes the first `closing` connections before the WebSocket handshake.
    async fn gateway_closing(closing: usize) -> Gateway {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws/lightspeed", listener.local_addr().unwrap());
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let (push, mut push_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let seen2 = seen.clone();
        tokio::spawn(async move {
            for _ in 0..closing {
                drop(listener.accept().await.unwrap());
            }
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let mut persistent = std::collections::HashSet::new();
            // Stream that carried the database 1 query.
            let mut inbox: Option<u16> = None;
            loop {
                let raw = tokio::select! {
                    m = ws.next() => match m {
                        Some(Ok(Message::Binary(b))) => b.to_vec(),
                        Some(Ok(_)) => continue,
                        _ => return,
                    },
                    Some(p) = push_rx.recv() => {
                        let id = inbox.expect("no inbox stream yet");
                        let out = encode_frames(&[data(id, p)], false);
                        ws.send(Message::binary(out)).await.unwrap();
                        continue;
                    }
                };
                let mut out = Vec::new();
                for f in decode(&raw) {
                    match f {
                        Frame::Ping => out.push(Frame::Pong),
                        Frame::EstablishStream {
                            stream_id,
                            parameters,
                        } => {
                            if parameters.is_empty() {
                                persistent.insert(stream_id);
                            }
                            out.push(Frame::EstablishStream {
                                stream_id,
                                parameters: br#"{"code":200}"#.to_vec(),
                            });
                        }
                        Frame::Data(d) => {
                            if d.requires_ack {
                                out.push(Frame::Ack {
                                    stream_id: d.stream_id,
                                    ack_id: d.ack_id,
                                });
                            }
                            let req: Value = serde_json::from_slice(&d.payload).unwrap();
                            if persistent.contains(&d.stream_id) && req["type"].as_u64() != Some(3)
                            {
                                let p: Value =
                                    serde_json::from_str(req["payload"].as_str().unwrap()).unwrap();
                                if p["database"] == 1 {
                                    inbox = Some(d.stream_id);
                                }
                            }
                            out.push(data(d.stream_id, answer(&req, &seen2)));
                        }
                        Frame::EndOfData { stream_id } => {
                            out.push(Frame::EndOfData { stream_id });
                        }
                        _ => {}
                    }
                }
                if !out.is_empty() {
                    let bytes = encode_frames(&out, false);
                    ws.send(Message::binary(bytes)).await.unwrap();
                }
            }
        });
        Gateway { url, seen, push }
    }

    fn options(url: &str) -> SocketOptions {
        SocketOptions {
            ws_url: url.to_owned(),
            origin: "https://www.facebook.com".into(),
            cookie_header: "c_user=1; xs=x".into(),
            user_agent: "test".into(),
            facebook: true,
            logging_id: false,
            app_stream_group: None,
            app_id: "2220391788200892".into(),
            user_id: "1".into(),
            device_id: "0c9a3e9b-8b8c-4d4e-9a2b-1f2e3d4c5b6a".into(),
        }
    }

    async fn next_table(
        rx: &mut mpsc::UnboundedReceiver<ClientEvent>,
        mut pred: impl FnMut(&LsTable) -> bool,
    ) -> LsTable {
        timeout(WAIT, async {
            loop {
                match rx.recv().await.expect("event channel closed") {
                    ClientEvent::Table(t) if pred(&t) => return *t,
                    _ => continue,
                }
            }
        })
        .await
        .expect("no matching table")
    }

    fn config() -> ClientConfig {
        ClientConfig {
            app_id: "2220391788200892".into(),
            version_id: 99,
            parent_thread_keys: vec![-1],
        }
    }

    #[tokio::test]
    async fn a_client_connects_after_a_failed_connect() {
        let gw = gateway_closing(2).await;
        let (tx, _rx) = mpsc::unbounded_channel();
        let client = Client::new(
            Socket::new(options(&gw.url)),
            config(),
            SyncState::new(),
            tx,
        );
        for _ in 0..2 {
            assert!(timeout(WAIT, client.connect()).await.unwrap().is_err());
            let reason = timeout(WAIT, client.drop_connection()).await.unwrap();
            assert!(!matches!(reason, DgwError::Stopped), "{reason}");
        }
        timeout(WAIT, client.connect())
            .await
            .expect("connect timed out")
            .expect("connect failed");
        client.disconnect().await;
    }

    #[tokio::test]
    async fn a_session_refused_while_connecting_is_told_apart() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws/lightspeed", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let _ = ws
                .close(Some(tokio_tungstenite::tungstenite::protocol::CloseFrame {
                    code: 4003.into(),
                    reason: "".into(),
                }))
                .await;
            while ws.next().await.is_some() {}
        });
        let (tx, _rx) = mpsc::unbounded_channel();
        let client = Client::new(Socket::new(options(&url)), config(), SyncState::new(), tx);
        assert!(timeout(WAIT, client.connect()).await.unwrap().is_err());
        let reason = timeout(WAIT, client.drop_connection()).await.unwrap();
        assert!(reason.is_unauthorized(), "{reason}");
    }

    #[tokio::test]
    async fn full_session_against_a_fake_gateway() {
        let gw = gateway().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let client = Client::new(
            Socket::new(options(&gw.url)),
            config(),
            SyncState::new(),
            tx,
        );
        timeout(WAIT, client.connect())
            .await
            .expect("connect timed out")
            .expect("connect failed");

        // Events so far: the chat list, the sync tables, then Connected.
        let mut got_thread = false;
        let mut connected = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                ClientEvent::Table(t) => {
                    got_thread |= t
                        .ls_delete_then_insert_thread
                        .iter()
                        .any(|th| th.thread_key == THREAD && th.snippet == "Bob: hi");
                }
                ClientEvent::Connected { reconnect } => {
                    assert!(!reconnect);
                    connected = true;
                }
            }
        }
        assert!(got_thread, "chat list table was not forwarded");
        assert!(connected, "no Connected event");

        let seen = gw.seen.lock().unwrap().clone();
        assert_eq!(seen[0], Seen::Tasks(vec![145, 145]), "{seen:?}");
        let db1: Vec<_> = seen
            .iter()
            .filter_map(|s| match s {
                Seen::Db {
                    db: 1,
                    kind,
                    cursor,
                } => Some((*kind, cursor.clone())),
                _ => None,
            })
            .collect();
        // Inbox: a cursor query from scratch, then the next page from "n1".
        assert_eq!(db1, vec![(2, None), (2, Some("n1".into()))], "{seen:?}");
        // Contacts start from sync params.
        assert!(
            seen.iter()
                .any(|s| matches!(s, Seen::Db { db: 2, kind: 1, .. })),
            "{seen:?}"
        );
        for db in [95, 104] {
            assert!(
                seen.iter()
                    .any(|s| matches!(s, Seen::Db { db: d, .. } if *d == db)),
                "database {db} not synced: {seen:?}"
            );
        }

        // Send: the server confirms with the message id.
        let mid = timeout(
            WAIT,
            client.send_text(THREAD, "7000000000000000001", "hi", None, None, false),
        )
        .await
        .expect("send timed out")
        .expect("send failed");
        assert_eq!(mid, "mid.$test1");
        assert_eq!(
            gw.seen.lock().unwrap().last(),
            Some(&Seen::Tasks(vec![46, 21]))
        );

        // With "Seen" turned off, sending says nothing about reading.
        client.set_read_on_send(false);
        let sending = client.send_text(THREAD, "7000000000000000003", "yo", None, None, false);
        assert!(timeout(WAIT, sending).await.unwrap().is_ok());
        assert_eq!(gw.seen.lock().unwrap().last(), Some(&Seen::Tasks(vec![46])));
        client.set_read_on_send(true);

        // Media: the uploaded ids go in attachment_fbids with send_type 3.
        let mid = timeout(
            WAIT,
            client.send_media(
                THREAD,
                "7000000000000000002",
                vec![9007199254740993],
                None,
                false,
            ),
        )
        .await
        .expect("media send timed out")
        .expect("media send failed");
        assert_eq!(mid, "mid.$test1");
        let seen = gw.seen.lock().unwrap().clone();
        assert_eq!(
            seen[seen.len() - 2..],
            [
                Seen::Tasks(vec![46, 21]),
                Seen::Media(3, vec![9007199254740993])
            ]
        );

        // A live message pushed on the inbox stream arrives as a table.
        gw.push
            .send(publish(
                None,
                vec![insert_message(
                    "live hello",
                    1_700_000_005_000,
                    "mid.$live",
                    "",
                    200,
                )],
            ))
            .unwrap();
        let t = next_table(&mut rx, |t| !t.ls_insert_message.is_empty()).await;
        let m = &t.ls_insert_message[0];
        assert_eq!(
            (m.text.as_str(), m.thread_key, m.message_id.as_str()),
            ("live hello", THREAD, "mid.$live")
        );
        assert_eq!(m.sender_id, 200);

        client.disconnect().await;
    }
}

#[cfg(test)]
mod network_tests {
    use super::*;
    use crate::proto::dgw::SocketOptions;

    /// Real TLS: the handshake must work (no crypto provider panic). github.com refuses the
    /// WebSocket upgrade with an HTTP status, which is the expected error.
    #[tokio::test]
    #[ignore = "needs network"]
    async fn wss_tls_handshake_works() {
        let socket = Socket::new(SocketOptions {
            ws_url: "wss://github.com/ws/lightspeed".into(),
            origin: "https://github.com".into(),
            user_agent: "test".into(),
            ..Default::default()
        });
        let err = socket
            .connect()
            .await
            .expect_err("github.com is not a gateway");
        let msg = err.to_string();
        println!("{msg}");
        assert!(msg.contains("failed to dial"), "{msg}");
        assert!(
            !msg.to_lowercase().contains("certificate") && !msg.to_lowercase().contains("tls"),
            "TLS failed: {msg}"
        );
    }
}

#[cfg(test)]
mod outcome_tests {
    use super::*;
    use crate::proto::table::{LsIssueNewError, LsReplaceOptimisticThread, LsResetUserBlockStatus};

    #[test]
    fn a_new_group_gets_the_real_key_or_the_refusal() {
        let mut t = LsTable::default();
        t.ls_replace_optimistic_thread
            .push(LsReplaceOptimisticThread {
                thread_key1: 10,
                thread_key2: 77,
                ..Default::default()
            });
        assert_eq!(create_group_outcome(&t, 10).unwrap(), 77);
        assert!(create_group_outcome(&t, 11).is_err(), "someone else's");
        assert!(create_group_outcome(&LsTable::default(), 10).is_err());
        t.ls_issue_new_error.push(LsIssueNewError {
            error_title: "Can't create".into(),
            ..Default::default()
        });
        let e = create_group_outcome(&t, 10).unwrap_err().to_string();
        assert_eq!(e, "Can't create");
    }

    #[test]
    fn a_block_is_refused_only_by_a_failed_reset_for_that_person() {
        let mut t = LsTable::default();
        assert!(block_outcome(&t, 7).is_ok());
        t.ls_reset_user_block_status.push(LsResetUserBlockStatus {
            contact_id: 8,
            success: false,
            ..Default::default()
        });
        assert!(block_outcome(&t, 7).is_ok());
        t.ls_reset_user_block_status.push(LsResetUserBlockStatus {
            contact_id: 7,
            success: false,
            ..Default::default()
        });
        assert!(block_outcome(&t, 7).is_err());
    }
}
