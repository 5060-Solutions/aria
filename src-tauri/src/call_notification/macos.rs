//! macOS: the plugin posts through `mac-notification-sys`, which delivers an
//! `NSUserNotification` with a random UUID as its identifier and never hands
//! that identifier back. Delivered notifications of this app are listed by
//! `NSUserNotificationCenter`, though, so the call's notification is found by
//! its title and text and removed from there. Posting is left to the plugin,
//! so the bundle identifier and the Communication Notifications setup it
//! posts under stay exactly as they were.

// NSUserNotification is deprecated, but it is what the plugin posts with.
#![allow(deprecated)]

use objc2::rc::Retained;
use objc2::{msg_send, ClassType};
use objc2_foundation::{NSString, NSUserNotificationCenter};

/// Removes this app's delivered notifications with exactly this title and
/// text, and returns how many it removed. Run it on the main thread.
pub fn remove_delivered(title: &str, body: &str) -> usize {
    // `defaultUserNotificationCenter` is nil in a process without a bundle
    // identifier; the generated binding would panic on that, so ask directly.
    let center: Option<Retained<NSUserNotificationCenter>> = unsafe {
        msg_send![
            NSUserNotificationCenter::class(),
            defaultUserNotificationCenter
        ]
    };
    let Some(center) = center else {
        return 0;
    };
    let text = |s: Option<Retained<NSString>>| s.map(|s| s.to_string());
    let mut removed = 0;
    for delivered in center.deliveredNotifications().iter() {
        if text(delivered.title()).as_deref() == Some(title)
            && text(delivered.informativeText()).as_deref() == Some(body)
        {
            center.removeDeliveredNotification(&delivered);
            removed += 1;
        }
    }
    removed
}
