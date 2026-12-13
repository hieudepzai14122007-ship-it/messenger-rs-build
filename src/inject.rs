//! Script injected into the Messenger page before it loads.
//!
//! It is the only JavaScript in the app, and it does three small jobs:
//! 1. bridges the web `Notification` API to native desktop notifications,
//! 2. sends clicks on external links to the default browser,
//! 3. adds desktop keyboard shortcuts (reload, zoom, hide, quit...).
//!
//! Everything it reports goes to Rust through `window.ipc.postMessage` as JSON
//! and is validated there (see `main.rs`).

use serde::Deserialize;

const SCRIPT: &str = r#"
(function () {
  "use strict";
  if (window.top !== window || window.__messengerRs) return;
  const INTERNAL = __INTERNAL_HOSTS__;
  const REDIRECTS = ["l.facebook.com", "lm.facebook.com", "l.messenger.com", "lm.messenger.com"];

  const post = (msg) => {
    try { window.ipc.postMessage(JSON.stringify(msg)); } catch (_) { /* host gone */ }
  };

  // ---- 1. Notifications -------------------------------------------------
  let nextId = 1;
  const live = new Map();

  class BridgedNotification extends EventTarget {
    constructor(title, options) {
      super();
      options = options || {};
      this.title = String(title == null ? "" : title);
      this.body = options.body == null ? "" : String(options.body);
      this.tag = options.tag == null ? "" : String(options.tag);
      this.icon = options.icon || "";
      this.data = options.data;
      this.silent = !!options.silent;
      this.onclick = null; this.onclose = null; this.onshow = null; this.onerror = null;
      this._id = nextId++;
      if (this.tag) {
        for (const [id, n] of live) if (n.tag === this.tag) live.delete(id);
      }
      live.set(this._id, this);
      // Keep memory bounded if the user never clicks anything.
      if (live.size > 100) live.delete(live.keys().next().value);
      post({ type: "notification", id: this._id, title: this.title, body: this.body, silent: this.silent,
             focused: document.hasFocus() && document.visibilityState === "visible" });
      setTimeout(() => this._fire("show"), 0);
    }
    close() { if (live.delete(this._id)) this._fire("close"); }
    _fire(name) {
      const ev = new Event(name, { cancelable: true });
      const handler = this["on" + name];
      if (typeof handler === "function") {
        try { handler.call(this, ev); } catch (e) { console.error(e); }
      }
      this.dispatchEvent(ev);
    }
    static get permission() { return "granted"; }
    static get maxActions() { return 0; }
    static requestPermission(cb) {
      if (typeof cb === "function") cb("granted");
      return Promise.resolve("granted");
    }
  }
  Object.defineProperty(window, "Notification", { value: BridgedNotification, writable: true, configurable: true });

  if (window.ServiceWorkerRegistration) {
    ServiceWorkerRegistration.prototype.showNotification = function (title, options) {
      new BridgedNotification(title, options);
      return Promise.resolve();
    };
    ServiceWorkerRegistration.prototype.getNotifications = function () {
      return Promise.resolve([]);
    };
  }
  if (navigator.permissions && navigator.permissions.query) {
    const query = navigator.permissions.query.bind(navigator.permissions);
    navigator.permissions.query = (desc) =>
      desc && desc.name === "notifications"
        ? Promise.resolve({ name: "notifications", state: "granted", onchange: null,
            addEventListener() {}, removeEventListener() {}, dispatchEvent() { return true; } })
        : query(desc);
  }

  // ---- 2. External links ------------------------------------------------
  const isInternal = (host) => INTERNAL.some((d) => host === d || host.endsWith("." + d));
  const onLink = (e) => {
    if (e.defaultPrevented || (e.type === "auxclick" && e.button !== 1)) return;
    const a = e.target && e.target.closest ? e.target.closest("a[href]") : null;
    if (!a) return;
    let url;
    try { url = new URL(a.href, location.href); } catch (_) { return; }
    if (url.protocol !== "http:" && url.protocol !== "https:") return;
    const host = url.hostname.toLowerCase();
    if (REDIRECTS.includes(host) || !isInternal(host)) {
      e.preventDefault();
      e.stopImmediatePropagation();
      post({ type: "open-external", url: url.href });
    }
  };
  document.addEventListener("click", onLink, true);
  document.addEventListener("auxclick", onLink, true);

  // ---- 3. Keyboard shortcuts --------------------------------------------
  const isMac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
  document.addEventListener("keydown", (e) => {
    const mod = isMac ? e.metaKey : e.ctrlKey;
    let action = null;
    if (e.key === "F5" || (mod && !e.shiftKey && !e.altKey && (e.key === "r" || e.key === "R"))) action = "reload";
    else if (mod && !e.altKey && (e.key === "=" || e.key === "+")) action = "zoom-in";
    else if (mod && !e.altKey && (e.key === "-" || e.key === "_")) action = "zoom-out";
    else if (mod && !e.altKey && e.key === "0") action = "zoom-reset";
    else if (mod && !e.shiftKey && !e.altKey && (e.key === "w" || e.key === "W")) action = "hide";
    else if (mod && !e.shiftKey && !e.altKey && (e.key === "q" || e.key === "Q")) action = "quit";
    else if (e.altKey && !mod && e.key === "ArrowLeft") action = "back";
    else if (e.altKey && !mod && e.key === "ArrowRight") action = "forward";
    if (action) {
      e.preventDefault();
      e.stopImmediatePropagation();
      post({ type: "shortcut", action: action });
    }
  }, true);

  // ---- Rust -> page ----------------------------------------------------
  window.__messengerRs = Object.freeze({
    clicked(id) {
      const n = live.get(id);
      if (!n) return;
      live.delete(id);
      window.focus();
      n._fire("click");
    },
  });
})();
"#;

/// The initialization script with the internal host list filled in.
pub fn script() -> String {
    SCRIPT.replace("__INTERNAL_HOSTS__", &crate::links::internal_hosts_js())
}

/// JS that tells the page a native notification was clicked.
pub fn notification_clicked_js(id: u64) -> String {
    format!("window.__messengerRs && window.__messengerRs.clicked({id});")
}

/// Messages the injected script sends to Rust.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum PageMessage {
    Notification {
        id: u64,
        #[serde(default)]
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        silent: bool,
        /// The page had keyboard focus when the notification was created.
        #[serde(default)]
        focused: bool,
    },
    OpenExternal {
        url: String,
    },
    Shortcut {
        action: Shortcut,
    },
}

#[derive(Debug, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub enum Shortcut {
    Reload,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Hide,
    Quit,
    Back,
    Forward,
}

/// Parses a message from the page; unknown or malformed messages are dropped.
pub fn parse(body: &str) -> Option<PageMessage> {
    if body.len() > 64 * 1024 {
        return None;
    }
    serde_json::from_str(body).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_has_hosts_filled_in() {
        let s = script();
        assert!(!s.contains("__INTERNAL_HOSTS__"));
        assert!(s.contains("\"messenger.com\""));
    }

    #[test]
    fn parses_messages() {
        assert_eq!(
            parse(r#"{"type":"notification","id":3,"title":"Ann","body":"hi","silent":false}"#),
            Some(PageMessage::Notification {
                id: 3,
                title: "Ann".into(),
                body: "hi".into(),
                silent: false,
                focused: false
            })
        );
        assert_eq!(
            parse(r#"{"type":"open-external","url":"https://rust-lang.org"}"#),
            Some(PageMessage::OpenExternal {
                url: "https://rust-lang.org".into()
            })
        );
        assert_eq!(
            parse(r#"{"type":"shortcut","action":"zoom-in"}"#),
            Some(PageMessage::Shortcut {
                action: Shortcut::ZoomIn
            })
        );
        assert_eq!(parse(r#"{"type":"shortcut","action":"format-disk"}"#), None);
        assert_eq!(parse("garbage"), None);
    }
}
