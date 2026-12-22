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
    /// The account `pinned` and `recent_stickers` belong to (0: not known yet).
    pub owner: i64,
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
    /// Show who is active (a green dot, "Active 5m ago").
    pub show_active: bool,
    /// Size of the text, and of everything around it, in percent.
    pub text_size: u32,
    /// Tell people when we have seen their messages.
    pub send_seen: bool,
    /// Tell people when we are typing.
    pub send_typing: bool,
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
            owner: 0,
            recent_stickers: Vec::new(),
            spell_check: true,
            spell_english: true,
            spell_vietnamese: true,
            dictionary: Vec::new(),
            show_active: true,
            text_size: 100,
            send_seen: true,
            send_typing: true,
        }
    }
}

fn path() -> Result<PathBuf> {
    Ok(crate::backend::store::data_dir()?.join("prefs.json"))
}

impl Prefs {
    /// Spell check is on: switched on, with a language to check.
    pub fn spell_check_on(&self) -> bool {
        self.spell_check && self.spell_langs().any()
    }

    /// Turns spell check off, or on. Turning it on with no language picked
    /// picks both again.
    pub fn toggle_spell_check(&mut self) {
        let on = !self.spell_check_on();
        self.spell_check = on;
        if on && !self.spell_langs().any() {
            self.spell_english = true;
            self.spell_vietnamese = true;
        }
    }

    /// This account is logged in now. Another one's pins and recent stickers go:
    /// they would count toward the pin limit with no way to unpin them. Returns
    /// whether there is something to save.
    pub fn set_owner(&mut self, me: i64) -> bool {
        // The demo shares these settings: its made-up person owns nothing.
        if me == 0 || me == self.owner || me == crate::backend::demo::MY_ID {
            return false;
        }
        // Settings saved before the owner was kept are this account's.
        if self.owner != 0 {
            self.pinned.clear();
            self.recent_stickers.clear();
        }
        self.owner = me;
        true
    }

    /// What the others may be told about us.
    pub fn privacy(&self) -> crate::model::Privacy {
        crate::model::Privacy {
            seen: self.send_seen,
            typing: self.send_typing,
        }
    }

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
    fn settings_from_before_these_existed_change_nothing() {
        let p = Prefs::from_json(br#"{"notifications": true}"#);
        assert_eq!(p.text_size, 100);
        assert_eq!(p.privacy(), crate::model::Privacy::default());
        let p = Prefs::from_json(br#"{"send_seen": false, "text_size": 125}"#);
        assert_eq!((p.privacy().seen, p.privacy().typing), (false, true));
        assert_eq!(p.text_size, 125);
    }

    #[test]
    fn spell_check_toggles_and_comes_back_with_a_language() {
        let mut p = Prefs::default();
        assert!(p.spell_check_on());
        p.toggle_spell_check();
        assert!(!p.spell_check_on() && !p.spell_check);
        p.toggle_spell_check();
        assert!(p.spell_check_on());
        // On, but with no language: off. Turning it on again picks both.
        p.spell_english = false;
        p.spell_vietnamese = false;
        assert!(!p.spell_check_on());
        p.toggle_spell_check();
        assert!(p.spell_check_on() && p.spell_english && p.spell_vietnamese);
    }

    #[test]
    fn another_account_starts_without_the_last_ones_pins() {
        let sticker = crate::model::Sticker {
            id: "5".into(),
            ..Default::default()
        };
        // Settings from before the owner was kept: the pins stay.
        let mut p = Prefs::from_json(br#"{"pinned": [5, 6]}"#);
        p.recent_stickers.push(sticker);
        assert!(p.set_owner(1));
        assert_eq!((p.pinned.len(), p.recent_stickers.len()), (2, 1));
        // The same account again, or one not known: nothing to do.
        assert!(!p.set_owner(1) && !p.set_owner(0));
        assert!(!p.set_owner(crate::backend::demo::MY_ID));
        assert_eq!(p.pinned.len(), 2);
        assert!(p.set_owner(2));
        assert!(p.pinned.is_empty() && p.recent_stickers.is_empty());
        assert_eq!(p.owner, 2);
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
            owner: 9,
            recent_stickers: vec![crate::model::Sticker {
                id: "5".into(),
                label: "Cat".into(),
                url: "https://x/5.png".into(),
                width: 240,
                height: 240,
                pack: "7".into(),
            }],
            spell_check: false,
            spell_english: true,
            spell_vietnamese: false,
            dictionary: vec!["Coucou".into()],
            show_active: false,
            text_size: 125,
            send_seen: false,
            send_typing: false,
        };
        let json = serde_json::to_vec(&p).unwrap();
        assert_eq!(Prefs::from_json(&json), p);
    }
}
