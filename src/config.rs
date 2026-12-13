//! User settings, stored as JSON in the OS config directory.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

pub const APP_DIR: &str = "messenger-rs";
pub const DEFAULT_URL: &str = "https://www.messenger.com/";

pub const MIN_ZOOM: f64 = 0.5;
pub const MAX_ZOOM: f64 = 2.5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    /// Logical size of the content area.
    pub width: f64,
    pub height: f64,
    /// Physical position of the outer window, if known.
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            width: 1100.0,
            height: 760.0,
            x: None,
            y: None,
            maximized: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Page loaded at startup.
    pub start_url: String,
    /// Closing the window hides it to the tray instead of quitting.
    pub close_to_tray: bool,
    /// Show desktop notifications for new messages.
    pub notifications: bool,
    /// Include the sender and message text in notifications.
    pub notification_preview: bool,
    /// Page zoom factor (1.0 = 100 %).
    pub zoom: f64,
    /// Custom user agent; `None` uses a sensible default for the platform.
    pub user_agent: Option<String>,
    pub window: WindowState,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            start_url: DEFAULT_URL.to_string(),
            close_to_tray: true,
            notifications: true,
            notification_preview: true,
            zoom: 1.0,
            user_agent: None,
            window: WindowState::default(),
        }
    }
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join(APP_DIR).join("config.json"))
    }

    /// Loads the config, falling back to defaults for a missing or broken file.
    pub fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Config>(&text) {
                Ok(cfg) => cfg.sanitized(),
                Err(err) => {
                    eprintln!("messenger-rs: ignoring invalid {}: {err}", path.display());
                    // Keep the broken file around instead of silently overwriting it.
                    let _ = fs::rename(&path, path.with_extension("json.bak"));
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    /// Writes the config atomically (temp file + rename).
    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let Ok(json) = serde_json::to_string_pretty(self) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, &path);
        }
    }

    fn sanitized(mut self) -> Self {
        if !self.zoom.is_finite() {
            self.zoom = 1.0;
        }
        self.zoom = self.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if !crate::links::is_web_url(&self.start_url) {
            self.start_url = DEFAULT_URL.to_string();
        }
        let w = &mut self.window;
        if !(w.width.is_finite() && w.width >= 360.0) {
            w.width = WindowState::default().width;
        }
        if !(w.height.is_finite() && w.height >= 360.0) {
            w.height = WindowState::default().height;
        }
        self
    }
}

/// Folder holding the webview profile (cookies = your login session).
pub fn webview_data_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join(APP_DIR).join("webview"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_json_fills_defaults() {
        let cfg: Config =
            serde_json::from_str(r#"{"zoom": 1.25, "window": {"width": 900}}"#).unwrap();
        assert_eq!(cfg.zoom, 1.25);
        assert_eq!(cfg.window.width, 900.0);
        assert_eq!(cfg.window.height, 760.0);
        assert!(cfg.close_to_tray);
        assert_eq!(cfg.start_url, DEFAULT_URL);
    }

    #[test]
    fn sanitize_fixes_bad_values() {
        let cfg = Config {
            zoom: 40.0,
            start_url: "javascript:alert(1)".into(),
            window: WindowState {
                width: 10.0,
                height: f64::NAN,
                ..Default::default()
            },
            ..Default::default()
        }
        .sanitized();
        assert_eq!(cfg.zoom, MAX_ZOOM);
        assert_eq!(cfg.start_url, DEFAULT_URL);
        assert_eq!(cfg.window.width, 1100.0);
        assert_eq!(cfg.window.height, 760.0);
    }

    #[test]
    fn roundtrip() {
        let cfg = Config::default();
        let back: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(cfg, back);
    }
}
