//! Backend: runs the protocol on a tokio runtime in a background thread and talks
//! to the UI through two channels of `model` types.

pub mod demo;
mod mapper;
mod store;

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use crate::model::{ConnState, ThreadKey, UiCommand, UiEvent};
use crate::proto::client::{
    Client, ClientConfig, ClientEvent, apply_page_sync, parent_thread_keys,
};
use crate::proto::dgw::{DgwError, Socket, SocketOptions};
use crate::proto::http::{Cookies, HttpClient, load_messages_page};
use crate::proto::sync::{CHANNEL_CONTACT, CHANNEL_MAILBOX, SyncParams, SyncState};
use crate::proto::table::LsTable;
use mapper::Mapper;

/// Start the real backend. Returns the UI's ends of the two channels.
pub fn spawn(
    ctx: egui::Context,
) -> (
    std::sync::mpsc::Sender<UiCommand>,
    std::sync::mpsc::Receiver<UiEvent>,
) {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<UiCommand>();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel::<UiEvent>();
    std::thread::Builder::new()
        .name("backend".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ev_tx.send(UiEvent::State(ConnState::Failed(format!(
                        "could not start: {e}"
                    ))));
                    ctx.request_repaint();
                    return;
                }
            };
            // Bridge the UI's blocking channel into the async world.
            let (async_cmd_tx, async_cmd_rx) = mpsc::unbounded_channel();
            std::thread::Builder::new()
                .name("backend-commands".into())
                .spawn(move || {
                    while let Ok(cmd) = cmd_rx.recv() {
                        if async_cmd_tx.send(cmd).is_err() {
                            break;
                        }
                    }
                })
                .expect("spawn command bridge");
            rt.block_on(Backend::new(ctx, ev_tx).run(async_cmd_rx));
        })
        .expect("spawn backend thread");
    (cmd_tx, ev_rx)
}

/// Results of background work, fed back into the main loop.
enum Internal {
    State(ConnState),
    Ready {
        client: Client,
        me: i64,
        name: String,
        page: Option<Box<LsTable>>,
    },
    SendDone {
        thread: ThreadKey,
        otid: String,
        result: Result<String, String>,
    },
    OlderDone {
        thread: ThreadKey,
    },
    Expired,
}

struct Backend {
    ctx: egui::Context,
    ui: std::sync::mpsc::Sender<UiEvent>,
    internal_tx: mpsc::UnboundedSender<Internal>,
    internal_rx: Option<mpsc::UnboundedReceiver<Internal>>,
    client_tx: mpsc::UnboundedSender<ClientEvent>,
    client_rx: Option<mpsc::UnboundedReceiver<ClientEvent>>,
    session: Option<Session>,
    mapper: Mapper,
}

struct Session {
    supervisor: JoinHandle<()>,
    retry: Arc<Notify>,
    client: Option<Client>,
    connected: bool,
}

impl Backend {
    fn new(ctx: egui::Context, ui: std::sync::mpsc::Sender<UiEvent>) -> Self {
        let (internal_tx, internal_rx) = mpsc::unbounded_channel();
        let (client_tx, client_rx) = mpsc::unbounded_channel();
        Self {
            ctx,
            ui,
            internal_tx,
            internal_rx: Some(internal_rx),
            client_tx,
            client_rx: Some(client_rx),
            session: None,
            mapper: Mapper::new(0),
        }
    }

    fn emit(&self, ev: UiEvent) {
        let _ = self.ui.send(ev);
        self.ctx.request_repaint();
    }

    fn emit_all(&self, evs: Vec<UiEvent>) {
        for ev in evs {
            let _ = self.ui.send(ev);
        }
        self.ctx.request_repaint();
    }

    async fn run(mut self, mut cmds: mpsc::UnboundedReceiver<UiCommand>) {
        let mut internal = self.internal_rx.take().expect("run once");
        let mut client_events = self.client_rx.take().expect("run once");

        match store::load_cookies() {
            Ok(Some(c)) => self.start_session(c),
            Ok(None) => self.emit(UiEvent::State(ConnState::LoggedOut)),
            Err(e) => {
                tracing::warn!(error = %e, "saved session unreadable");
                self.emit(UiEvent::State(ConnState::LoggedOut));
            }
        }

        loop {
            tokio::select! {
                cmd = cmds.recv() => match cmd {
                    Some(cmd) => self.on_command(cmd),
                    None => break, // the UI closed
                },
                Some(ev) = internal.recv() => self.on_internal(ev),
                Some(ev) = client_events.recv() => self.on_client_event(ev),
            }
        }
        self.stop_session().await;
    }

    fn start_session(&mut self, cookies: Cookies) {
        let retry = Arc::new(Notify::new());
        let supervisor = tokio::spawn(supervise(
            cookies,
            self.internal_tx.clone(),
            self.client_tx.clone(),
            retry.clone(),
        ));
        self.session = Some(Session {
            supervisor,
            retry,
            client: None,
            connected: false,
        });
    }

    async fn stop_session(&mut self) {
        if let Some(s) = self.session.take() {
            s.supervisor.abort();
            if let Some(c) = s.client {
                c.disconnect().await;
            }
        }
        self.mapper = Mapper::new(0);
    }

    fn client(&self) -> Option<&Client> {
        self.session
            .as_ref()
            .filter(|s| s.connected)
            .and_then(|s| s.client.as_ref())
    }

    fn on_command(&mut self, cmd: UiCommand) {
        match cmd {
            UiCommand::Login { cookies } => match Cookies::parse(&cookies) {
                Ok(c) if c.is_logged_in() => {
                    if let Some(s) = self.session.take() {
                        s.supervisor.abort();
                    }
                    self.mapper = Mapper::new(0);
                    self.start_session(c);
                }
                Ok(_) => self.emit(UiEvent::State(ConnState::Failed(
                    "These cookies are not logged in: c_user and xs are both needed.".into(),
                ))),
                Err(e) => self.emit(UiEvent::State(ConnState::Failed(format!(
                    "Could not read the cookies: {e}"
                )))),
            },
            UiCommand::Logout => {
                if let Some(s) = self.session.take() {
                    s.supervisor.abort();
                    if let Some(c) = s.client {
                        tokio::spawn(async move { c.disconnect().await });
                    }
                }
                if let Err(e) = store::delete_cookies() {
                    tracing::warn!(error = %e, "could not delete the saved session");
                }
                self.mapper = Mapper::new(0);
                self.emit(UiEvent::State(ConnState::LoggedOut));
            }
            UiCommand::Retry => {
                if let Some(s) = &self.session {
                    s.retry.notify_one();
                } else if let Ok(Some(c)) = store::load_cookies() {
                    self.start_session(c);
                }
            }
            UiCommand::OpenThread { thread } => {
                let Some(client) = self.client().cloned() else {
                    return;
                };
                if self.mapper.thread(thread).is_some_and(|t| t.encrypted) {
                    return;
                }
                let load = !self.mapper.has_messages(thread);
                let read_ts = self
                    .mapper
                    .thread(thread)
                    .filter(|t| t.unread)
                    .map(|t| t.last_activity_ms);
                tokio::spawn(async move {
                    if load && let Err(e) = client.fetch_messages(thread, None).await {
                        tracing::warn!(thread, error = %e, "loading the chat failed");
                    }
                    if let Some(ts) = read_ts
                        && let Err(e) = client.mark_read(thread, ts).await
                    {
                        tracing::debug!(thread, error = %e, "mark read failed");
                    }
                });
            }
            UiCommand::LoadOlder { thread } => {
                let Some(client) = self.client().cloned() else {
                    self.emit(UiEvent::OlderLoaded {
                        thread,
                        has_more: true,
                    });
                    return;
                };
                if !self.mapper.has_more_before(thread) {
                    self.emit(UiEvent::OlderLoaded {
                        thread,
                        has_more: false,
                    });
                    return;
                }
                let before = self.mapper.oldest_message(thread);
                self.mapper.expect_older(thread);
                let tx = self.internal_tx.clone();
                tokio::spawn(async move {
                    if let Err(e) = client.fetch_messages(thread, before).await {
                        tracing::warn!(thread, error = %e, "loading older messages failed");
                    } else {
                        // Give the pages time to arrive on the sync stream.
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                    let _ = tx.send(Internal::OlderDone { thread });
                });
            }
            UiCommand::SendText { thread, text, otid } => {
                let pending = self.mapper.pending_message(thread, &otid, &text);
                self.emit(UiEvent::MessagesUpserted {
                    thread,
                    messages: vec![pending],
                });
                if self.mapper.thread(thread).is_some_and(|t| t.encrypted) {
                    let result =
                        Err("End-to-end encrypted chats are not supported yet.".to_string());
                    self.on_internal(Internal::SendDone {
                        thread,
                        otid,
                        result,
                    });
                    return;
                }
                let Some(client) = self.client().cloned() else {
                    let result = Err("Not connected.".to_string());
                    self.on_internal(Internal::SendDone {
                        thread,
                        otid,
                        result,
                    });
                    return;
                };
                let tx = self.internal_tx.clone();
                tokio::spawn(async move {
                    let result = client
                        .send_text(thread, &otid, &text)
                        .await
                        .map_err(|e| format!("{e:#}"));
                    if let Err(e) = &result {
                        tracing::warn!(thread, error = %e, "send failed");
                    }
                    let _ = tx.send(Internal::SendDone {
                        thread,
                        otid,
                        result,
                    });
                });
            }
        }
    }

    fn on_internal(&mut self, ev: Internal) {
        match ev {
            Internal::State(state) => {
                if let Some(s) = &mut self.session {
                    s.connected = state == ConnState::Connected;
                }
                self.emit(UiEvent::State(state));
            }
            Internal::Ready {
                client,
                me,
                name,
                page,
            } => {
                self.mapper = Mapper::new(me);
                if let Some(s) = &mut self.session {
                    s.client = Some(client);
                }
                self.emit(UiEvent::Me { user_id: me, name });
                if let Some(page) = page {
                    let evs = self.mapper.apply(&page);
                    self.emit_all(evs);
                }
            }
            Internal::SendDone {
                thread,
                otid,
                result,
            } => {
                self.mapper.resolve_pending(thread, &otid, &result);
                self.emit(UiEvent::SendResult {
                    thread,
                    otid,
                    result,
                });
            }
            Internal::OlderDone { thread } => {
                if let Some(ev) = self.mapper.older_done(thread) {
                    self.emit(ev);
                }
            }
            Internal::Expired => {
                if let Some(s) = self.session.take() {
                    s.supervisor.abort();
                }
                if let Err(e) = store::delete_cookies() {
                    tracing::warn!(error = %e, "could not delete the expired session");
                }
                self.emit(UiEvent::State(ConnState::Failed(
                    "Your Facebook session expired. Log in again with fresh cookies.".into(),
                )));
            }
        }
    }

    fn on_client_event(&mut self, ev: ClientEvent) {
        match ev {
            ClientEvent::Table(table) => {
                if !table.unknown.is_empty() {
                    tracing::debug!(unknown = ?table.unknown, "unhandled table functions");
                }
                let evs = self.mapper.apply(&table);
                self.emit_all(evs);
            }
            ClientEvent::Connected { reconnect } => {
                tracing::info!(reconnect, "connected and synced");
                if !reconnect && let Some(client) = self.client().cloned() {
                    // Fill the chat list a bit beyond the first page.
                    tokio::spawn(async move {
                        for _ in 0..2 {
                            match client.fetch_more_threads(1).await {
                                Ok(true) => tokio::time::sleep(Duration::from_millis(500)).await,
                                Ok(false) => break,
                                Err(e) => {
                                    tracing::debug!(error = %e, "fetching more chats failed");
                                    break;
                                }
                            }
                        }
                    });
                }
            }
        }
    }
}

fn is_auth_error(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<DgwError>()
            .is_some_and(DgwError::is_unauthorized)
    }) || crate::proto::http::is_session_expired(e)
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(match attempt {
        0 | 1 => 2,
        2 => 5,
        3 => 10,
        4 => 30,
        _ => 60,
    })
}

/// Load the page, then keep the socket connected until the task is aborted.
async fn supervise(
    cookies: Cookies,
    internal: mpsc::UnboundedSender<Internal>,
    client_events: mpsc::UnboundedSender<ClientEvent>,
    retry: Arc<Notify>,
) {
    let state = |s: ConnState| {
        let _ = internal.send(Internal::State(s));
    };

    // 1. The messages page: configs, tokens and the first chats.
    let mut attempt = 0u32;
    let (client, http) = loop {
        state(if attempt == 0 {
            ConnState::LoadingPage
        } else {
            ConnState::Reconnecting {
                attempt,
                error: "loading Messenger".into(),
            }
        });
        match prepare(&cookies, &internal, client_events.clone()).await {
            Ok(v) => break v,
            Err(e) if is_auth_error(&e) => {
                tracing::warn!(error = %e, "session rejected");
                let _ = internal.send(Internal::Expired);
                return;
            }
            Err(e) => {
                attempt += 1;
                tracing::warn!(
                    error = format!("{e:#}"),
                    attempt,
                    "loading the messages page failed"
                );
                state(ConnState::Reconnecting {
                    attempt,
                    error: format!("{e:#}"),
                });
                tokio::select! {
                    _ = tokio::time::sleep(backoff(attempt)) => {},
                    _ = retry.notified() => {},
                }
            }
        }
    };
    drop(http);

    // 2. The realtime socket, reconnecting as needed.
    let mut attempt = 0u32;
    loop {
        state(if attempt == 0 {
            ConnState::Connecting
        } else {
            ConnState::Reconnecting {
                attempt,
                error: "connecting".into(),
            }
        });
        let error = match client.connect().await {
            Ok(()) => {
                attempt = 0;
                state(ConnState::Connected);
                let reason = client.socket().closed().await;
                if reason.is_unauthorized() {
                    let _ = internal.send(Internal::Expired);
                    return;
                }
                reason.to_string()
            }
            Err(e) if is_auth_error(&e) => {
                let _ = internal.send(Internal::Expired);
                return;
            }
            Err(e) => {
                client.disconnect().await;
                format!("{e:#}")
            }
        };
        attempt += 1;
        tracing::warn!(error = %error, attempt, "disconnected");
        state(ConnState::Reconnecting { attempt, error });
        tokio::select! {
            _ = tokio::time::sleep(backoff(attempt)) => {},
            _ = retry.notified() => {},
        }
    }
}

/// Page load and client setup (MX LoadMessagesPage + setupConfigs).
async fn prepare(
    cookies: &Cookies,
    internal: &mpsc::UnboundedSender<Internal>,
    client_events: mpsc::UnboundedSender<ClientEvent>,
) -> Result<(Client, HttpClient)> {
    let http = HttpClient::new(cookies.clone()).context("creating the HTTP client")?;
    let (page, table) = load_messages_page(&http).await?;
    // Cookies may have been refreshed by the server.
    if let Err(e) = store::save_cookies(&http.cookies()) {
        tracing::warn!(error = %e, "could not save the session");
    }

    let mut sync = SyncState::new();
    sync.params = SyncParams {
        mailbox: page.sync_params.mailbox.clone(),
        contact: page.sync_params.contact.clone(),
        e2ee: page.sync_params.e2ee.clone(),
    };
    let had_page_sync = table
        .as_ref()
        .is_some_and(|t| apply_page_sync(&mut sync, t));
    if !had_page_sync || sync.cursor(1).is_empty() {
        // MX syncs these over GraphQL here; asking the socket with sync params
        // returns the same snapshot.
        tracing::info!(
            had_page_sync,
            "no usable page sync data, syncing from scratch"
        );
        sync.reset_to_sync_params(1, CHANNEL_MAILBOX);
        sync.reset_to_sync_params(2, CHANNEL_CONTACT);
        sync.reset_to_sync_params(95, CHANNEL_CONTACT);
    }
    let ptks = table.as_ref().map(parent_thread_keys).unwrap_or_default();

    let cfg = ClientConfig {
        app_id: page.app_id.clone(),
        version_id: page.version_id,
        parent_thread_keys: ptks,
    };
    let socket = Socket::new(SocketOptions {
        ws_url: http.endpoints().dgw_lightspeed_wss(),
        origin: http.endpoints().base.clone(),
        cookie_header: http.cookies().header(),
        user_agent: http.user_agent().to_string(),
        facebook: true,
        logging_id: page.dgw_logging_id,
        app_stream_group: page.dgw_app_stream_group.clone(),
        app_id: page.app_id.clone(),
        user_id: page.user_id.to_string(),
        device_id: store::device_id(page.device_id.as_deref()),
    });
    let client = Client::new(socket, cfg, sync, client_events);
    let _ = internal.send(Internal::Ready {
        client: client.clone(),
        me: page.user_id,
        name: page.name.clone(),
        page: table.map(Box::new),
    });
    Ok((client, http))
}
