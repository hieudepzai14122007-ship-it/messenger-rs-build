//! System tray icon and its menu.

use crate::config::Config;
use crate::icon;
use tray_icon::menu::{CheckMenuItem, Menu, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

const TRAY_ICON_SIZE: u32 = 64;

/// What a tray menu click asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    Reload,
    ToggleNotifications(bool),
    TogglePreview(bool),
    ToggleCloseToTray(bool),
    SignOut,
    Quit,
}

pub struct Tray {
    icon: TrayIcon,
    show: MenuItem,
    reload: MenuItem,
    notifications: CheckMenuItem,
    preview: CheckMenuItem,
    close_to_tray: CheckMenuItem,
    sign_out: MenuItem,
    quit: MenuItem,
    plain_icon: Option<Icon>,
    badge_icon: Option<Icon>,
    unread: u32,
}

fn make_icon(badge: bool) -> Option<Icon> {
    Icon::from_rgba(
        icon::render(TRAY_ICON_SIZE, badge),
        TRAY_ICON_SIZE,
        TRAY_ICON_SIZE,
    )
    .ok()
}

impl Tray {
    /// Creates the tray icon. Returns `None` where the desktop has no tray
    /// (for example GNOME without the AppIndicator extension).
    pub fn create(cfg: &Config) -> Option<Tray> {
        // libappindicator is loaded at runtime on Linux and panics if missing.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Self::build(cfg)));
        match result {
            Ok(Ok(tray)) => Some(tray),
            Ok(Err(err)) => {
                eprintln!("messenger-rs: no tray icon: {err}");
                None
            }
            Err(_) => {
                eprintln!("messenger-rs: no tray icon (system tray library unavailable)");
                None
            }
        }
    }

    fn build(cfg: &Config) -> Result<Tray, Box<dyn std::error::Error>> {
        let show = MenuItem::new("Show Messenger", true, None);
        let reload = MenuItem::new("Reload", true, None);
        let notifications = CheckMenuItem::new("Notifications", true, cfg.notifications, None);
        let preview = CheckMenuItem::new("Message previews", true, cfg.notification_preview, None);
        let close_to_tray = CheckMenuItem::new("Close to tray", true, cfg.close_to_tray, None);
        let sign_out = MenuItem::new("Sign out && clear data", true, None);
        let quit = MenuItem::new("Quit", true, None);

        let menu = Menu::new();
        menu.append_items(&[
            &show,
            &reload,
            &PredefinedMenuItem::separator(),
            &notifications,
            &preview,
            &close_to_tray,
            &PredefinedMenuItem::separator(),
            &sign_out,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;

        let plain_icon = make_icon(false);
        let badge_icon = make_icon(true);
        let mut builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Messenger")
            .with_menu_on_left_click(false);
        if let Some(icon) = plain_icon.clone() {
            builder = builder.with_icon(icon);
        }
        let icon = builder.build()?;

        Ok(Tray {
            icon,
            show,
            reload,
            notifications,
            preview,
            close_to_tray,
            sign_out,
            quit,
            plain_icon,
            badge_icon,
            unread: 0,
        })
    }

    /// Maps a menu event to an action.
    pub fn action_for(&self, id: &MenuId) -> Option<TrayAction> {
        if id == self.show.id() {
            Some(TrayAction::Show)
        } else if id == self.reload.id() {
            Some(TrayAction::Reload)
        } else if id == self.notifications.id() {
            Some(TrayAction::ToggleNotifications(
                self.notifications.is_checked(),
            ))
        } else if id == self.preview.id() {
            Some(TrayAction::TogglePreview(self.preview.is_checked()))
        } else if id == self.close_to_tray.id() {
            Some(TrayAction::ToggleCloseToTray(
                self.close_to_tray.is_checked(),
            ))
        } else if id == self.sign_out.id() {
            Some(TrayAction::SignOut)
        } else if id == self.quit.id() {
            Some(TrayAction::Quit)
        } else {
            None
        }
    }

    pub fn is_tray_icon(&self, id: &tray_icon::TrayIconId) -> bool {
        self.icon.id() == id
    }

    /// Updates the tooltip and the red badge.
    pub fn set_unread(&mut self, unread: u32) {
        if unread == self.unread {
            return;
        }
        let had_badge = self.unread > 0;
        self.unread = unread;
        let tooltip = match unread {
            0 => "Messenger".to_string(),
            1 => "Messenger - 1 unread chat".to_string(),
            n => format!("Messenger - {n} unread chats"),
        };
        let _ = self.icon.set_tooltip(Some(tooltip));
        if had_badge != (unread > 0) {
            let icon = if unread > 0 {
                self.badge_icon.clone()
            } else {
                self.plain_icon.clone()
            };
            let _ = self.icon.set_icon(icon);
        }
    }
}
