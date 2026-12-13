//! Native desktop notifications (Windows toasts, macOS Notification Center,
//! freedesktop notifications on Linux).

use notify_rust::Notification;

const MAX_BODY_CHARS: usize = 240;

fn truncate(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// Shows a notification on a background thread. `on_click` runs (on that
/// thread) if the user clicks the notification.
pub fn show(title: &str, body: &str, silent: bool, on_click: impl FnOnce() + Send + 'static) {
    let title = truncate(
        if title.trim().is_empty() {
            "Messenger"
        } else {
            title
        },
        120,
    );
    let body = truncate(body, MAX_BODY_CHARS);
    let spawned = std::thread::Builder::new()
        .name("notification".into())
        .spawn(move || {
            let mut n = Notification::new();
            n.summary(&title).body(&body).appname("Messenger");
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                n.icon("internet-chat")
                    .hint(notify_rust::Hint::Category("im.received".into()))
                    .action("default", "Open");
                if silent {
                    n.hint(notify_rust::Hint::SuppressSound(true));
                }
            }
            #[cfg(not(all(unix, not(target_os = "macos"))))]
            let _ = silent;

            let handle = match n.show() {
                Ok(handle) => handle,
                Err(err) => {
                    eprintln!("messenger-rs: could not show notification: {err}");
                    return;
                }
            };

            #[cfg(windows)]
            {
                use notify_rust::NotificationResponse;
                let _ = handle.wait_for_response(move |response: &NotificationResponse| {
                    if matches!(
                        response,
                        NotificationResponse::Default | NotificationResponse::Action(_)
                    ) {
                        on_click();
                    }
                });
            }
            #[cfg(not(windows))]
            handle.wait_for_action(move |action| {
                if action == "default" {
                    on_click();
                }
            });
        });
    if let Err(err) = spawned {
        eprintln!("messenger-rs: could not spawn notification thread: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::truncate;

    #[test]
    fn truncates_on_char_boundaries() {
        assert_eq!(truncate("  hello  ", 10), "hello");
        assert_eq!(truncate("xin chào các bạn", 8), "xin c...");
        assert_eq!(truncate("ééééé", 5), "ééééé");
    }
}
