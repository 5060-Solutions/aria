//! Linux: `notify-rust` returns a handle for a shown notification, and the
//! handle can close it (`CloseNotification`). Holding the handle also keeps
//! the D-Bus connection that sent it open, which servers like GNOME's need to
//! keep showing it.

pub use notify_rust::NotificationHandle as Handle;

/// Shows the notification and returns its handle, or `None` when there is no
/// notification server to show it.
pub fn show(title: &str, body: &str) -> Option<Handle> {
    notify_rust::Notification::new()
        .summary(title)
        .body(body)
        .auto_icon()
        .show()
        .ok()
}

/// Closes the notification.
pub fn close(handle: Handle) {
    handle.close();
}
