//! The Rust log, kept in a small rotating file as well as on stderr.
//!
//! The app used to log to stderr only, which nobody sees when it is launched
//! from the Dock or at login, so a failure after hours of running left no
//! record. The file lives in the app's log directory (on macOS
//! `~/Library/Logs/com.5060solutions.aria/aria.log`), is capped at
//! [`MAX_BYTES`], and at most [`KEEP`] files are kept: `aria.log`,
//! `aria.log.1`, `aria.log.2`.
//!
//! It carries exactly what stderr does, at the same filter (`info` unless
//! `RUST_LOG` says otherwise). SIP message bodies are logged at debug level
//! only, and redacted there.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The file's name in the log directory.
pub const FILE_NAME: &str = "aria.log";
/// Rotate once the current file would grow past this.
pub const MAX_BYTES: u64 = 5 * 1024 * 1024;
/// How many files are kept, the current one included.
pub const KEEP: usize = 3;

/// A log file that is rotated by size.
struct Rotating {
    dir: PathBuf,
    file: File,
    len: u64,
    max: u64,
    keep: usize,
}

impl Rotating {
    fn open(dir: &Path, max: u64, keep: usize) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(FILE_NAME))?;
        let len = file.metadata()?.len();
        Ok(Self {
            dir: dir.to_path_buf(),
            file,
            len,
            max,
            keep: keep.max(1),
        })
    }

    fn path(&self, n: usize) -> PathBuf {
        if n == 0 {
            self.dir.join(FILE_NAME)
        } else {
            self.dir.join(format!("{FILE_NAME}.{n}"))
        }
    }

    fn write_record(&mut self, buf: &[u8]) -> io::Result<()> {
        if self.len > 0 && self.len + buf.len() as u64 > self.max {
            self.rotate()?;
        }
        self.file.write_all(buf)?;
        self.len += buf.len() as u64;
        Ok(())
    }

    /// `aria.log` becomes `aria.log.1`, `.1` becomes `.2`, and so on; the
    /// oldest beyond `keep` is deleted.
    fn rotate(&mut self) -> io::Result<()> {
        let _ = std::fs::remove_file(self.path(self.keep - 1));
        for n in (1..self.keep).rev() {
            let _ = std::fs::rename(self.path(n - 1), self.path(n));
        }
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path(0))?;
        self.len = 0;
        Ok(())
    }
}

/// The file the log goes to once [`start`] has run.
static FILE: Mutex<Option<Rotating>> = Mutex::new(None);

/// Start writing the log to `dir` as well. Records logged before this went
/// to stderr only. Returns the current file's path.
pub fn start(dir: &Path) -> io::Result<PathBuf> {
    let rotating = Rotating::open(dir, MAX_BYTES, KEEP)?;
    let path = rotating.path(0);
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some(rotating);
    Ok(path)
}

/// What `env_logger` writes to: stderr, and the file once there is one. A
/// failure to write the file never fails the log call.
pub struct Tee;

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(buf);
        if let Some(file) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = file.write_record(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stderr().flush();
        if let Some(file) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = file.file.flush();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aria-log-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    /// The file never grows past its cap, and only `KEEP` files are kept,
    /// the newest records in `aria.log`.
    #[test]
    fn the_log_rotates_by_size_and_keeps_three_files() {
        let dir = scratch_dir();
        let mut log = Rotating::open(&dir, 100, 3).unwrap();
        for i in 0..20 {
            log.write_record(format!("record {i:02} {}\n", "x".repeat(30)).as_bytes())
                .unwrap();
        }
        assert_eq!(names(&dir), ["aria.log", "aria.log.1", "aria.log.2"]);
        for name in names(&dir) {
            let len = std::fs::metadata(dir.join(&name)).unwrap().len();
            assert!(len <= 100, "{name} is {len} bytes");
        }
        let newest = std::fs::read_to_string(dir.join("aria.log")).unwrap();
        assert!(newest.contains("record 19"), "{newest}");
        let older = std::fs::read_to_string(dir.join("aria.log.1")).unwrap();
        assert!(!older.contains("record 19"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A restart appends to the file it finds, and still respects the cap.
    #[test]
    fn a_restart_appends_and_counts_what_is_there() {
        let dir = scratch_dir();
        Rotating::open(&dir, 100, 3)
            .unwrap()
            .write_record(&[b'a'; 80])
            .unwrap();
        let mut log = Rotating::open(&dir, 100, 3).unwrap();
        log.write_record(&[b'b'; 30]).unwrap();
        assert_eq!(names(&dir), ["aria.log", "aria.log.1"]);
        assert_eq!(std::fs::read(dir.join("aria.log")).unwrap(), [b'b'; 30]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
