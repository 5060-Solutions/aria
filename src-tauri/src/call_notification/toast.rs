//! Windows: `notify-rust` shows toasts without a tag, and the Action Center
//! can only remove a toast by its tag and group. A call's toast is therefore
//! shown here, with the call as its tag, under the same app id the plugin
//! uses, and removed through the toast history.

use windows::core::{Result, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

/// Make sure WinRT can be used on this thread. Already initialized, or
/// initialized the other way, is fine.
fn init_winrt() {
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
}

/// Shows the toast `xml` tagged `tag` in `group`, as the app `app_id`.
pub fn show(app_id: &str, group: &str, tag: &str, xml: &str) -> Result<()> {
    init_winrt();
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    toast.SetTag(&HSTRING::from(tag))?;
    toast.SetGroup(&HSTRING::from(group))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))?.Show(&toast)
}

/// Removes the toast tagged `tag` in `group` of the app `app_id`, on screen
/// and in the Action Center.
pub fn remove(app_id: &str, group: &str, tag: &str) -> Result<()> {
    init_winrt();
    ToastNotificationManager::History()?.RemoveGroupedTagWithId(
        &HSTRING::from(tag),
        &HSTRING::from(group),
        &HSTRING::from(app_id),
    )
}
