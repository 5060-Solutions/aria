//! Reading the operating system's Focus / Do Not Disturb state, so the app can
//! mirror it to the account's Do Not Disturb (the policy is in
//! `src/utils/focusDnd.ts`, which sets the PBX flag through `pbx_me`).
//!
//! What each platform offers, as of this writing:
//! - macOS: Focus status is read through `INFocusStatusCenter`, which only
//!   works for an app with the Focus Status entitlement. That is an Apple
//!   grant, not a code change, so macOS reports [`FocusState::Unknown`] until
//!   it is granted (see the PR).
//! - Windows: Focus Assist and Quiet Hours have no documented Win32 or WinRT
//!   state API, so Windows reports `Unknown`.
//! - Linux (GNOME): the notification "show banners" switch is the setting that
//!   Do Not Disturb turns off, and it is public through gsettings. Other
//!   desktops report `Unknown`.
//!
//! `Unknown` means "do not change anything", which is what the sync needs: a
//! platform that cannot tell must not flip the account's DND.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
/// Off-platform the probe only answers `Unknown`, so On and Off are never built there.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum FocusState {
    On,
    Off,
    Unknown,
}

/// Parse `gsettings get org.gnome.desktop.notifications show-banners`, which
/// prints `true` or `false`. Anything else is `Unknown`.
#[cfg(any(target_os = "linux", test))]
pub fn parse_show_banners(output: &str) -> FocusState {
    match output.trim() {
        "false" => FocusState::On,
        "true" => FocusState::Off,
        _ => FocusState::Unknown,
    }
}

#[cfg(target_os = "linux")]
fn platform_state() -> FocusState {
    std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.notifications", "show-banners"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map_or(FocusState::Unknown, |o| {
            parse_show_banners(&String::from_utf8_lossy(&o.stdout))
        })
}

#[cfg(not(target_os = "linux"))]
fn platform_state() -> FocusState {
    FocusState::Unknown
}

/// The OS Focus state now. Never blocks on the UI; gsettings answers in a few
/// milliseconds.
#[tauri::command]
pub async fn os_focus_state() -> FocusState {
    tokio::task::spawn_blocking(platform_state)
        .await
        .unwrap_or(FocusState::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gsettings_banners_off_means_focus_on() {
        assert_eq!(parse_show_banners("false\n"), FocusState::On);
        assert_eq!(parse_show_banners("true\n"), FocusState::Off);
    }

    #[test]
    fn anything_else_is_unknown_so_nothing_is_changed() {
        assert_eq!(parse_show_banners(""), FocusState::Unknown);
        assert_eq!(parse_show_banners("No such schema"), FocusState::Unknown);
    }
}
