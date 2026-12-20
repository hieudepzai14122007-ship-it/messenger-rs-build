//! The unread count outside the window: the Dock badge on macOS. (The window
//! title and the tray icon show it everywhere; see `ui`.) Also the app's
//! identity for the system: its AppUserModelID on Windows, which notifications
//! and the taskbar use, and its bundle id on macOS.

/// Windows: the app's AppUserModelID. Also set on the installer's Start menu
/// shortcut (`installer/windows/messenger-native.iss`): keep them the same.
#[cfg(windows)]
pub const APP_USER_MODEL_ID: &str = "MessengerNative.App";

/// macOS: the bundle id in `installer/macos/Info.plist`.
#[cfg(target_os = "macos")]
pub const BUNDLE_ID: &str = "io.github.messenger-rs-build.messenger-native";

/// Call once at startup, on the main thread.
pub fn init() {
    #[cfg(windows)]
    windows::init();
}

/// Shows the unread count (0 hides it).
pub fn set_count(count: usize) {
    #[cfg(target_os = "macos")]
    macos::set_count(count);
    #[cfg(not(target_os = "macos"))]
    let _ = count;
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    pub fn set_count(count: usize) {
        // AppKit only from the main thread (the UI's).
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        let tile = app.dockTile();
        let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
        tile.setBadgeLabel(label.as_deref());
    }
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

    use super::APP_USER_MODEL_ID;
    use crate::desktop::winreg;

    /// Registers the AppUserModelID for this user, with the app's name and
    /// icon, so its notifications show as "Messenger Native" even without the
    /// installer's shortcut, and makes this process use it.
    pub fn init() {
        let key = format!(r"Software\Classes\AppUserModelId\{APP_USER_MODEL_ID}");
        if let Err(e) = winreg::set_string(&key, "DisplayName", crate::desktop::APP_NAME) {
            tracing::warn!(error = %e, "could not register the app for notifications");
        }
        if let Some(icon) = icon_file() {
            let _ = winreg::set_string(&key, "IconUri", &icon.to_string_lossy());
        }
        let id = winreg::wide(APP_USER_MODEL_ID);
        // SAFETY: a valid NUL-terminated wide string, read during the call.
        let hr = unsafe { SetCurrentProcessExplicitAppUserModelID(id.as_ptr()) };
        if hr < 0 {
            tracing::warn!(hr, "could not set the AppUserModelID");
        }
    }

    /// The tray icon as a PNG in the data folder, for notifications.
    fn icon_file() -> Option<std::path::PathBuf> {
        let path = crate::backend::store::data_dir().ok()?.join("icon.png");
        if !path.exists() {
            let size = 64;
            let rgba = crate::desktop::icon::rgba(size, false);
            let img = image::RgbaImage::from_raw(size, size, rgba)?;
            img.save(&path).ok()?;
        }
        Some(path)
    }
}
