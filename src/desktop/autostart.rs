//! Starting the app when you log in to the computer, hidden in the tray
//! (`--background`). Each system's own per-user mechanism, no helper process:
//!
//! - Windows: the `HKCU\…\CurrentVersion\Run` value "Messenger Native".
//! - macOS: `~/Library/LaunchAgents/<bundle id>.plist`.
//! - Linux: `~/.config/autostart/messenger-native.desktop` (XDG autostart).

use std::path::Path;

/// The argument the autostart entry passes: start hidden in the tray.
pub const BACKGROUND_ARG: &str = "--background";

/// Is the app set to start with the computer?
pub fn is_enabled() -> bool {
    platform::is_enabled()
}

/// Turns starting with the computer on or off. On writes the entry for the
/// program that runs now, so call it again after the app moved.
pub fn set_enabled(on: bool) -> Result<(), String> {
    let result = if on {
        // The path from the start: after an update, Linux reports the replaced
        // program as "(deleted)".
        let exe = crate::update::exe().map_err(|e| e.to_string())?;
        platform::enable(exe)
    } else {
        platform::disable()
    };
    match &result {
        Ok(()) => tracing::info!(on, "start with the computer"),
        Err(e) => tracing::warn!(on, error = %e, "could not change starting with the computer"),
    }
    result
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::desktop::winreg;

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Where Task Manager and Settings keep which of them are switched off.
    const APPROVED_KEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const VALUE: &str = crate::desktop::APP_NAME;

    pub fn is_enabled() -> bool {
        // An odd first byte means switched off; no value means on.
        let switched_off =
            winreg::first_byte(APPROVED_KEY, VALUE).is_some_and(|state| state & 1 == 1);
        winreg::get_string(RUN_KEY, VALUE).is_some() && !switched_off
    }

    pub fn enable(exe: &Path) -> Result<(), String> {
        let command = format!("\"{}\" {BACKGROUND_ARG}", exe.display());
        winreg::set_string(RUN_KEY, VALUE, &command)?;
        // Turned on here: undo a switch-off made in Task Manager.
        winreg::delete_value(APPROVED_KEY, VALUE)
    }

    pub fn disable() -> Result<(), String> {
        winreg::delete_value(RUN_KEY, VALUE)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::PathBuf;

    use super::*;

    fn plist_path() -> Result<PathBuf, String> {
        let home = dirs::home_dir().ok_or("no home folder")?;
        Ok(home
            .join("Library/LaunchAgents")
            .join(format!("{}.plist", crate::desktop::badge::BUNDLE_ID)))
    }

    pub fn is_enabled() -> bool {
        plist_path().is_ok_and(|p| p.exists())
    }

    pub fn enable(exe: &Path) -> Result<(), String> {
        let path = plist_path()?;
        let body = launch_agent(crate::desktop::badge::BUNDLE_ID, &exe.to_string_lossy());
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, body).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn disable() -> Result<(), String> {
        match std::fs::remove_file(plist_path()?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

/// A launchd agent that runs `exe --background` at login.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn launch_agent(label: &str, exe: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>{BACKGROUND_ARG}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
        xml_escape(label),
        xml_escape(exe)
    )
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use std::path::PathBuf;

    use super::*;

    fn desktop_path() -> Result<PathBuf, String> {
        let config = dirs::config_dir().ok_or("no config folder")?;
        Ok(config.join("autostart").join("messenger-native.desktop"))
    }

    pub fn is_enabled() -> bool {
        desktop_path().is_ok_and(|p| p.exists())
    }

    pub fn enable(exe: &Path) -> Result<(), String> {
        let path = desktop_path()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, desktop_entry(&exe.to_string_lossy()))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn disable() -> Result<(), String> {
        match std::fs::remove_file(desktop_path()?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

/// An XDG autostart entry that runs `exe --background`.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn desktop_entry(exe: &str) -> String {
    // Exec quoting (Desktop Entry spec): inside double quotes, escape " ` $ \.
    let mut quoted = String::from("\"");
    for c in exe.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={}\n\
         Comment=Start Messenger Native in the background\n\
         Exec={quoted} {BACKGROUND_ARG}\n\
         Icon=internet-group-chat\n\
         Terminal=false\n\
         X-GNOME-Autostart-enabled=true\n",
        crate::desktop::APP_NAME
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_quotes_the_program() {
        let e = desktop_entry("/home/an $odd \"name\"/bin/messenger-native");
        assert!(
            e.contains(r#"Exec="/home/an \$odd \"name\"/bin/messenger-native" --background"#),
            "{e}"
        );
        assert!(e.starts_with("[Desktop Entry]\nType=Application\n"));
    }

    #[test]
    fn launch_agent_escapes_xml() {
        let p = launch_agent("a.b", "/Applications/A & B.app/Contents/MacOS/x");
        assert!(p.contains("<string>/Applications/A &amp; B.app/Contents/MacOS/x</string>"));
        assert!(p.contains("<string>--background</string>"));
        assert!(p.contains("<key>RunAtLoad</key>\n\t<true/>"));
    }
}
