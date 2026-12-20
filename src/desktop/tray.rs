//! The tray icon: clicking it shows the window; its menu has *Open Messenger*,
//! a *Notifications* check item and *Quit*. With unread chats the icon gets a
//! red dot and its tooltip says how many.
//!
//! Windows and macOS: `tray-icon`, made on the main thread (the UI's). Linux: a
//! StatusNotifierItem over D-Bus (`ksni`), shown by KDE, Cinnamon, XFCE, and
//! GNOME with the AppIndicator extension. Without one the tray is not there,
//! and closing the window quits as before.

use super::{DesktopEvent, Events};

/// The tray icon while the app runs; `None` from [`Tray::start`] when the
/// desktop has no tray.
pub struct Tray {
    inner: platform::Inner,
    unread: usize,
    notifications: bool,
}

impl Tray {
    pub fn start(events: Events, notifications: bool) -> Option<Self> {
        match platform::Inner::start(events, notifications) {
            Ok(inner) => Some(Self {
                inner,
                unread: 0,
                notifications,
            }),
            Err(e) => {
                tracing::info!(error = %e, "no tray icon");
                None
            }
        }
    }

    /// Unread chats, for the icon's dot and tooltip.
    pub fn set_unread(&mut self, unread: usize) {
        if unread != self.unread {
            self.unread = unread;
            self.inner.set_unread(unread);
        }
    }

    /// Keeps the menu's check item in step with the setting.
    pub fn set_notifications(&mut self, on: bool) {
        if on != self.notifications {
            self.notifications = on;
            self.inner.set_notifications(on);
        }
    }
}

fn tooltip(unread: usize) -> String {
    match unread {
        0 => super::APP_NAME.to_string(),
        1 => format!("{}: 1 unread chat", super::APP_NAME),
        n => format!("{}: {n} unread chats", super::APP_NAME),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use ksni::blocking::{Handle, TrayMethods};
    use ksni::menu::{CheckmarkItem, StandardItem};

    use super::*;
    use crate::desktop::icon;

    struct SniTray {
        events: Events,
        unread: usize,
        notifications: bool,
    }

    impl ksni::Tray for SniTray {
        fn id(&self) -> String {
            "messenger-native".into()
        }

        fn title(&self) -> String {
            crate::desktop::APP_NAME.into()
        }

        fn category(&self) -> ksni::Category {
            ksni::Category::Communications
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            [22, 32, 48]
                .into_iter()
                .map(|size| ksni::Icon {
                    width: size,
                    height: size,
                    data: icon::argb(size as u32, self.unread > 0),
                })
                .collect()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: tooltip(self.unread),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            self.events.send(DesktopEvent::Show);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            vec![
                StandardItem {
                    label: "Open Messenger".into(),
                    activate: Box::new(|t: &mut Self| t.events.send(DesktopEvent::Show)),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: "Notifications".into(),
                    checked: self.notifications,
                    activate: Box::new(|t: &mut Self| {
                        t.events.send(DesktopEvent::ToggleNotifications);
                    }),
                    ..Default::default()
                }
                .into(),
                ksni::MenuItem::Separator,
                StandardItem {
                    label: "Quit".into(),
                    activate: Box::new(|t: &mut Self| t.events.send(DesktopEvent::Quit)),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    pub struct Inner(Handle<SniTray>);

    impl Inner {
        pub fn start(events: Events, notifications: bool) -> Result<Self, String> {
            SniTray {
                events,
                unread: 0,
                notifications,
            }
            .spawn()
            .map(Inner)
            .map_err(|e| e.to_string())
        }

        pub fn set_unread(&mut self, unread: usize) {
            self.0.update(|t| t.unread = unread);
        }

        pub fn set_notifications(&mut self, on: bool) {
            self.0.update(|t| t.notifications = on);
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod platform {
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    use super::*;
    use crate::desktop::icon;

    const OPEN: &str = "open";
    const NOTIFICATIONS: &str = "notifications";
    const QUIT: &str = "quit";

    pub struct Inner {
        icon: TrayIcon,
        notifications: CheckMenuItem,
    }

    fn tray_image(unread: bool) -> Option<Icon> {
        // 32 px: crisp at 200% on Windows; macOS scales it to the menu bar.
        Icon::from_rgba(icon::rgba(32, unread), 32, 32).ok()
    }

    impl Inner {
        pub fn start(events: Events, notifications: bool) -> Result<Self, String> {
            let menu = Menu::new();
            let check =
                CheckMenuItem::with_id(NOTIFICATIONS, "Notifications", true, notifications, None);
            menu.append_items(&[
                &MenuItem::with_id(OPEN, "Open Messenger", true, None),
                &check,
                &PredefinedMenuItem::separator(),
                &MenuItem::with_id(QUIT, "Quit", true, None),
            ])
            .map_err(|e| e.to_string())?;

            let on_menu = events.clone();
            // Runs on another thread: menu items (`Rc`) can't be used here.
            MenuEvent::set_event_handler(Some(move |e: MenuEvent| match e.id.as_ref() {
                OPEN => on_menu.send(DesktopEvent::Show),
                NOTIFICATIONS => on_menu.send(DesktopEvent::ToggleNotifications),
                QUIT => on_menu.send(DesktopEvent::Quit),
                _ => {}
            }));
            // Windows: a left click shows the window (the right click opens
            // the menu). macOS opens the menu on any click.
            TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = e
                {
                    events.send(DesktopEvent::Show);
                }
            }));

            let mut builder = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip(tooltip(0));
            if let Some(image) = tray_image(false) {
                builder = builder.with_icon(image);
            }
            #[cfg(windows)]
            {
                builder = builder.with_menu_on_left_click(false);
            }
            let icon = builder.build().map_err(|e| e.to_string())?;
            Ok(Self {
                icon,
                notifications: check,
            })
        }

        pub fn set_unread(&mut self, unread: usize) {
            if let Err(e) = self.icon.set_icon(tray_image(unread > 0)) {
                tracing::debug!(error = %e, "tray icon");
            }
            let _ = self.icon.set_tooltip(Some(tooltip(unread)));
        }

        pub fn set_notifications(&mut self, on: bool) {
            self.notifications.set_checked(on);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tooltip_counts_unread_chats() {
        assert_eq!(super::tooltip(0), "Messenger Native");
        assert_eq!(super::tooltip(1), "Messenger Native: 1 unread chat");
        assert_eq!(super::tooltip(4), "Messenger Native: 4 unread chats");
    }
}
