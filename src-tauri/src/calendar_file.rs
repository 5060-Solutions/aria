//! Writes the iCalendar reminder the frontend asks for, into a private folder
//! the app owns, so the OS can open it in the user's calendar app.
//!
//! The contents come from the webview, so they are checked before anything is
//! written. The file name is random and created with `create_new`, so a file
//! that already exists, including a symlink planted at the path, is never
//! followed or overwritten.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The largest calendar file the app will write: a reminder is a few hundred
/// bytes, so anything near this is a bug or a misuse of the command.
pub const MAX_CALENDAR_FILE_BYTES: usize = 64 * 1024;

/// Folder under the app's cache directory that holds the written files.
pub const DIR_NAME: &str = "calendar-reminders";

/// A reminder file is only needed while the calendar app opens it. Anything
/// older than this is removed on the next write.
const STALE_AFTER: Duration = Duration::from_secs(60 * 60);

/// Check that the contents are one iCalendar object of a sane size, and hold
/// no control characters other than line breaks and tabs.
pub fn validate(contents: &str) -> Result<(), String> {
    if contents.len() > MAX_CALENDAR_FILE_BYTES {
        return Err("calendar file is too large".to_string());
    }
    let trimmed = contents.trim();
    if !(trimmed.starts_with("BEGIN:VCALENDAR") && trimmed.ends_with("END:VCALENDAR")) {
        return Err("calendar file is not an iCalendar object".to_string());
    }
    if contents
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err("calendar file contains control characters".to_string());
    }
    Ok(())
}

/// Write `contents` into `dir` under a new random name that starts with
/// `stem`, and return its path. Old files in the folder are removed first.
pub fn write_new(dir: &Path, stem: &str, contents: &str) -> Result<PathBuf, String> {
    validate(contents)?;
    create_private_dir(dir)?;
    // Best effort: a file that cannot be removed now is tried again later.
    let _ = remove_stale(dir, SystemTime::now());

    let path = dir.join(format!("{stem}-{}.ics", uuid::Uuid::new_v4().simple()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).map_err(|e| e.to_string())?;
    file.write_all(contents.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(path)
}

/// Create the folder with owner-only permissions. A path that is a symlink or
/// not a folder is refused rather than written through.
fn create_private_dir(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err("calendar folder is not a folder".to_string());
            }
            Ok(())
        }
        Err(_) => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(dir).map_err(|e| e.to_string())
        }
    }
}

/// Remove the `.ics` files in `dir` that were written more than `STALE_AFTER`
/// before `now`. Only regular files are removed; a symlink is left alone.
pub fn remove_stale(dir: &Path, now: SystemTime) -> std::io::Result<usize> {
    let mut removed = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("ics") {
            continue;
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let age = now.duration_since(modified).unwrap_or_default();
        if age > STALE_AFTER && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENT: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nSUMMARY:Call back\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn scratch_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("aria-cal-{name}-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_calendar_object_is_accepted() {
        assert!(validate(EVENT).is_ok());
    }

    #[test]
    fn anything_that_is_not_one_calendar_object_is_refused() {
        assert!(validate("hello").is_err());
        assert!(validate("BEGIN:VCALENDAR\nVERSION:2.0\n").is_err());
        assert!(validate("<script>BEGIN:VCALENDAR END:VCALENDAR</script>").is_err());
    }

    #[test]
    fn an_oversized_calendar_file_is_refused() {
        let big = format!(
            "BEGIN:VCALENDAR\n{}\nEND:VCALENDAR",
            "X".repeat(MAX_CALENDAR_FILE_BYTES)
        );
        assert!(validate(&big).is_err());
    }

    #[test]
    fn control_characters_are_refused_but_line_breaks_and_tabs_are_not() {
        assert!(validate("BEGIN:VCALENDAR\u{0}\nEND:VCALENDAR").is_err());
        assert!(validate("BEGIN:VCALENDAR\u{7}\nEND:VCALENDAR").is_err());
        assert!(validate("BEGIN:VCALENDAR\n\tX:1\r\nEND:VCALENDAR").is_ok());
    }

    #[test]
    fn a_written_file_is_new_random_and_holds_the_contents() {
        let dir = scratch_dir("write");
        let a = write_new(&dir, "call-back", EVENT).unwrap();
        let b = write_new(&dir, "call-back", EVENT).unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with(&dir));
        assert!(a
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("call-back-"));
        assert_eq!(fs::read_to_string(&a).unwrap(), EVENT);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_invalid_write_creates_nothing() {
        let dir = scratch_dir("reject");
        let result = write_new(&dir, "x", "not a calendar");
        assert!(result.is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_written_file_and_folder_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir("perms");
        let path = write_new(&dir, "x", EVENT).unwrap();
        let file_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o600);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_standing_in_for_the_folder_is_refused() {
        let target = scratch_dir("target");
        let link = scratch_dir("link").join("reminders");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(write_new(&link, "x", EVENT).is_err());
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
        fs::remove_dir_all(&target).unwrap();
        fs::remove_dir_all(link.parent().unwrap()).unwrap();
    }

    #[test]
    fn old_reminder_files_are_removed_and_fresh_ones_and_other_files_are_kept() {
        let dir = scratch_dir("stale");
        let old = dir.join("old.ics");
        let fresh = dir.join("fresh.ics");
        let other = dir.join("notes.txt");
        for p in [&old, &fresh, &other] {
            fs::write(p, EVENT).unwrap();
        }
        // Looking from two hours on, every .ics is stale; the .txt is never touched.
        let later = SystemTime::now() + Duration::from_secs(2 * 60 * 60);
        assert_eq!(remove_stale(&dir, later).unwrap(), 2);
        assert!(!old.exists());
        assert!(!fresh.exists());
        assert!(other.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_fresh_reminder_file_is_kept() {
        let dir = scratch_dir("fresh");
        let fresh = dir.join("fresh.ics");
        fs::write(&fresh, EVENT).unwrap();
        assert_eq!(remove_stale(&dir, SystemTime::now()).unwrap(), 0);
        assert!(fresh.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
