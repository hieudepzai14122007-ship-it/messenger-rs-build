//! Settings for the desktop integration, kept in `prefs.json` in the app's data
//! folder. They are not secret and stay when you log out.

use std::path::PathBuf;

use anyhow::{Context, Result};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Show a system notification when a new message arrives.
    pub notifications: bool,
    /// Put who wrote and what in the notification (otherwise just "New message").
    pub notification_preview: bool,
    /// Closing the window keeps the app running in the tray.
    pub run_in_background: bool,
    /// Start the app (hidden in the tray) when you log in to the computer. The
    /// system's own autostart entry is the truth; this mirrors it.
    pub start_on_login: bool,
    /// The "still running in the background" notice was shown once already.
    pub told_about_tray: bool,
    /// Light or dark colours, or whichever the system uses.
    pub theme: ThemeChoice,
    /// The chat list's filter tab.
    pub chat_filter: ChatFilter,
    /// Chats pinned to the top of the list, top first (kept on this computer).
    pub pinned: Vec<i64>,
    /// Stickers sent lately, newest first, for the picker's Recent row.
    pub recent_stickers: Vec<crate::model::Sticker>,
    /// Underline misspelled words in the message box.
    pub spell_check: bool,
    /// Check against the English dictionary.
    pub spell_english: bool,
    /// Check against the Vietnamese dictionary.
    pub spell_vietnamese: bool,
    /// Words added with "Add to dictionary".
    pub dictionary: Vec<String>,
}

/// Which chats the list shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatFilter {
    #[default]
    All,
    Unread,
    Groups,
    /// Message requests (only shown here).
    Requests,
}

/// The app's colours.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// Follow the system's light or dark mode.
    #[default]
    System,
    Light,
    Dark,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            notifications: true,
            notification_preview: true,
            run_in_background: true,
            start_on_login: false,
            told_about_tray: false,
            theme: ThemeChoice::System,
            chat_filter: ChatFilter::All,
            pinned: Vec::new(),
            recent_stickers: Vec::new(),
            spell_check: true,
            spell_english: true,
            spell_vietnamese: true,
            dictionary: Vec::new(),
        }
    }
}

fn path() -> Result<PathBuf> {
    Ok(crate::backend::store::data_dir()?.join("prefs.json"))
}

impl Prefs {
    /// The dictionaries spell check uses.
    pub fn spell_langs(&self) -> crate::spell::Langs {
        crate::spell::Langs {
            english: self.spell_english,
            vietnamese: self.spell_vietnamese,
        }
    }

    /// The saved settings, or the defaults when there are none (or they can't be read).
    pub fn load() -> Self {
        let Ok(path) = path() else {
            return Self::default();
        };
        match std::fs::read(&path) {
            Ok(bytes) => Self::from_json(&bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                tracing::warn!(error = %e, "could not read the settings; using the defaults");
                Self::default()
            }
        }
    }

    fn from_json(bytes: &[u8]) -> Self {
        serde_json::from_slice(bytes).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "the settings file is damaged; using the defaults");
            Self::default()
        })
    }

    pub fn save(&self) -> Result<()> {
        let json = serde_json::to_vec_pretty(self)?;
        let path = path()?;
        crate::backend::store::write_private(&path, &json)
            .with_context(|| format!("saving {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_notify_and_run_in_background() {
        let p = Prefs::default();
        assert!(p.notifications && p.notification_preview && p.run_in_background);
        assert!(!p.start_on_login);
    }

    #[test]
    fn missing_fields_take_defaults_and_damage_is_ignored() {
        let p = Prefs::from_json(br#"{"notifications": false}"#);
        assert!(!p.notifications);
        assert!(p.notification_preview && p.run_in_background);
        assert_eq!(p.theme, ThemeChoice::System);
        assert_eq!(
            Prefs::from_json(br#"{"theme": "dark"}"#).theme,
            ThemeChoice::Dark
        );
        assert_eq!(Prefs::from_json(b"not json"), Prefs::default());
        let p = Prefs::from_json(br#"{"chat_filter": "unread", "pinned": [5]}"#);
        assert_eq!((p.chat_filter, p.pinned), (ChatFilter::Unread, vec![5]));
        let p = Prefs::from_json(br#"{"spell_vietnamese": false}"#);
        assert!(p.spell_check && p.spell_english && !p.spell_vietnamese);
        assert!(p.dictionary.is_empty());
    }

    #[test]
    fn round_trips() {
        let p = Prefs {
            notifications: false,
            notification_preview: false,
            run_in_background: false,
            start_on_login: true,
            told_about_tray: true,
            theme: ThemeChoice::Dark,
            chat_filter: ChatFilter::Groups,
            pinned: vec![3, 1],
            recent_stickers: vec![crate::model::Sticker {
                id: "5".into(),
                label: "Cat".into(),
                url: "https://x/5.png".into(),
                width: 240,
                height: 240,
            }],
            spell_check: false,
            spell_english: true,
            spell_vietnamese: false,
            dictionary: vec!["Coucou".into()],
        };
        let json = serde_json::to_vec(&p).unwrap();
        assert_eq!(Prefs::from_json(&json), p);
    }
}
