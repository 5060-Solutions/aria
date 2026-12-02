//! Encryption at rest for call recordings and the app's sensitive local data.
//!
//! Recordings used to sit in the data directory as plain WAV files, and the
//! call history and contacts in the webview's localStorage, readable by anything
//! that could read the disk. They are now sealed with AES-256-GCM under a key
//! held in the OS keychain (Keychain, Credential Manager, Secret Service) —
//! the same place the SIP passwords live — rather than beside the data.
//!
//! What this protects against: another user of the machine, a stolen or
//! imaged disk, a backup that leaves the keychain behind. What it does not:
//! software running as the signed-in user, which can ask the keychain for the
//! key exactly as Aria does, or read the memory of the running app.
//!
//! Files are encrypted in 64 KiB chunks (the STREAM construction): each chunk
//! has its own nonce built from a per-file random prefix, a counter and a
//! last-chunk flag, so a recording is never held in memory twice, a chunk
//! cannot be reordered or dropped, and a truncated file is an error rather
//! than a shorter recording.
//!
//! Failing safe is the other half of the job. The key is created once; if the
//! keychain later has no key but encrypted data was written, that is key loss,
//! and a new key is never generated over it, since that would turn data that
//! might come back (a restored keychain) into data that cannot. Every error
//! names which of these it is, so the UI can say so, and no path here deletes
//! anything it could not first read back.

use aes_gcm::aead::array::typenum::U12;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

/// First bytes of every encrypted file. A WAV starts with `RIFF`, so this
/// cannot be mistaken for one, which is how readers tell the two apart.
const MAGIC: &[u8; 8] = b"ARIAENC1";
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
const PREFIX: usize = 7;
const HEADER: usize = MAGIC.len() + 4 + PREFIX;
/// A header claiming a larger chunk is damaged or hostile; refusing it keeps a
/// bad file from asking for gigabytes of buffer.
const MAX_CHUNK: usize = 16 * 1024 * 1024;

const RECORDING_CONTEXT: &[u8] = b"recording";
/// Left beside the file while it is being encrypted. Never a name a recording
/// or a store entry has, so a sweep can remove it without looking inside.
const TMP_SUFFIX: &str = ".enc-tmp";

/// Which way the key or the data failed. The webview shows a different
/// message for each, so they are separate codes rather than one string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Code {
    /// The keychain cannot be reached (locked, denied, no Secret Service).
    /// Nothing has been lost; the data is left as it is.
    KeyUnavailable,
    /// Encrypted data exists but its key is gone. Not regenerated.
    KeyLost,
    /// A file that is encrypted but does not decrypt: damaged, or sealed
    /// under a different key.
    Corrupt,
    Io,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AtRestError {
    pub code: Code,
    pub message: String,
}

impl AtRestError {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    fn io(context: &str, e: &io::Error) -> Self {
        Self::new(Code::Io, format!("{context}: {e}"))
    }
}

impl std::fmt::Display for AtRestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<String> for AtRestError {
    fn from(message: String) -> Self {
        Self::new(Code::Io, message)
    }
}

impl From<AtRestError> for String {
    fn from(e: AtRestError) -> String {
        e.message
    }
}

/// Where the key lives. The OS keychain in the app; a fake in tests.
pub trait KeyVault: Send + Sync {
    /// `Ok(None)` is "reachable, and nothing stored"; `Err` is "cannot say".
    /// The difference decides between creating a key and refusing to.
    fn load(&self) -> Result<Option<Vec<u8>>, String>;
    fn store(&self, key: &[u8]) -> Result<(), String>;
}

#[cfg(not(feature = "dev-insecure"))]
const KEYCHAIN_SERVICE: &str = "aria-softphone";
#[cfg(not(feature = "dev-insecure"))]
const KEYCHAIN_USER: &str = "at-rest-key";

/// The OS keychain, through the same `keyring` crate the passwords use.
#[cfg(not(feature = "dev-insecure"))]
pub struct KeychainVault {
    /// False on Linux without a Secret Service, where the keyring falls back to
    /// the kernel's, which does not survive a reboot. A key kept there would be
    /// gone at the next boot while the data it sealed stayed, so such a session
    /// is treated as having no keychain and nothing is encrypted.
    persistent: bool,
}

#[cfg(not(feature = "dev-insecure"))]
impl KeychainVault {
    pub fn new(persistent: bool) -> Self {
        Self { persistent }
    }

    fn entry(&self) -> Result<keyring::Entry, String> {
        if !self.persistent {
            return Err("this session has no persistent keychain (no Secret Service)".to_string());
        }
        keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_USER).map_err(|e| e.to_string())
    }
}

#[cfg(not(feature = "dev-insecure"))]
impl KeyVault for KeychainVault {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        match self.entry()?.get_secret() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn store(&self, key: &[u8]) -> Result<(), String> {
        self.entry()?.set_secret(key).map_err(|e| e.to_string())
    }
}

/// A key file in the data directory, for development builds only: the same
/// reason `dev-insecure` keeps passwords in a file, to avoid keychain prompts
/// on every rebuild. It gives no protection against anything.
#[cfg(feature = "dev-insecure")]
pub struct FileVault(pub PathBuf);

#[cfg(feature = "dev-insecure")]
impl KeyVault for FileVault {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(&self.0) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn store(&self, key: &[u8]) -> Result<(), String> {
        std::fs::write(&self.0, key).map_err(|e| e.to_string())
    }
}

// ── The stream format ───────────────────────────────────────────────────────

fn cipher(key: &[u8; 32]) -> Aes256Gcm {
    // A 32-byte slice is the one length this accepts.
    Aes256Gcm::new_from_slice(key).expect("AES-256 key is 32 bytes")
}

fn nonce(prefix: &[u8; PREFIX], counter: u32, last: bool) -> Nonce<U12> {
    let mut n = [0_u8; 12];
    n[..PREFIX].copy_from_slice(prefix);
    n[PREFIX..PREFIX + 4].copy_from_slice(&counter.to_be_bytes());
    n[11] = u8::from(last);
    Nonce::from(n)
}

/// Read until `buf` is full or the input ends, returning how much was read.
/// `Read::read` may return short counts mid-stream, which would put a chunk
/// boundary somewhere the decryptor does not expect it.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

fn encrypt_stream_with(
    key: &[u8; 32],
    context: &[u8],
    chunk: usize,
    input: &mut impl Read,
    output: &mut impl Write,
) -> Result<[u8; 32], AtRestError> {
    let io_err = |e: io::Error| AtRestError::io("encrypting", &e);
    let cipher = cipher(key);
    let mut prefix = [0_u8; PREFIX];
    fill_random(&mut prefix);

    let mut header = Vec::with_capacity(HEADER + context.len());
    header.extend_from_slice(MAGIC);
    header.extend_from_slice(&(chunk as u32).to_be_bytes());
    header.extend_from_slice(&prefix);
    output.write_all(&header).map_err(io_err)?;
    // The context rides in the authenticated data, not the file, so a file
    // moved to where it does not belong fails to open.
    header.extend_from_slice(context);

    let mut sha = Sha256::new();
    let mut cur = vec![0_u8; chunk];
    let mut next = vec![0_u8; chunk];
    let mut n = read_full(input, &mut cur).map_err(io_err)?;
    let mut counter = 0_u32;
    loop {
        // One chunk of lookahead is how the last chunk is known to be last.
        let m = read_full(input, &mut next).map_err(io_err)?;
        let last = m == 0;
        sha.update(&cur[..n]);
        let sealed = cipher
            .encrypt(
                &nonce(&prefix, counter, last),
                Payload {
                    msg: &cur[..n],
                    aad: &header,
                },
            )
            .map_err(|_| AtRestError::new(Code::Io, "encryption failed"))?;
        output.write_all(&sealed).map_err(io_err)?;
        if last {
            break;
        }
        std::mem::swap(&mut cur, &mut next);
        n = m;
        counter = counter
            .checked_add(1)
            .ok_or_else(|| AtRestError::new(Code::Io, "file too large to encrypt"))?;
    }
    Ok(sha.finalize().into())
}

fn encrypt_stream(
    key: &[u8; 32],
    context: &[u8],
    input: &mut impl Read,
    output: &mut impl Write,
) -> Result<[u8; 32], AtRestError> {
    encrypt_stream_with(key, context, CHUNK, input, output)
}

fn decrypt_stream(
    key: &[u8; 32],
    context: &[u8],
    input: &mut impl Read,
    output: &mut impl Write,
) -> Result<[u8; 32], AtRestError> {
    let corrupt = |why: &str| {
        AtRestError::new(
            Code::Corrupt,
            format!("encrypted data cannot be read ({why}): it is damaged or was sealed with a different key"),
        )
    };
    let io_err = |e: io::Error| AtRestError::io("decrypting", &e);

    let mut header = [0_u8; HEADER];
    if read_full(input, &mut header).map_err(io_err)? < HEADER || &header[..MAGIC.len()] != MAGIC {
        return Err(corrupt("no header"));
    }
    let chunk = u32::from_be_bytes(header[8..12].try_into().expect("4 bytes")) as usize;
    if chunk == 0 || chunk > MAX_CHUNK {
        return Err(corrupt("bad chunk size"));
    }
    let mut prefix = [0_u8; PREFIX];
    prefix.copy_from_slice(&header[12..]);
    let mut aad = header.to_vec();
    aad.extend_from_slice(context);

    let cipher = cipher(key);
    let mut sha = Sha256::new();
    let sealed_len = chunk + TAG;
    let mut cur = vec![0_u8; sealed_len];
    let mut next = vec![0_u8; sealed_len];
    let mut n = read_full(input, &mut cur).map_err(io_err)?;
    let mut counter = 0_u32;
    loop {
        let m = read_full(input, &mut next).map_err(io_err)?;
        let last = m == 0;
        let plain = cipher
            .decrypt(
                &nonce(&prefix, counter, last),
                Payload {
                    msg: &cur[..n],
                    aad: &aad,
                },
            )
            // Also what a dropped tail looks like: the chunk before the cut
            // was sealed as not-last.
            .map_err(|_| corrupt("authentication failed"))?;
        sha.update(&plain);
        output.write_all(&plain).map_err(io_err)?;
        if last {
            break;
        }
        std::mem::swap(&mut cur, &mut next);
        n = m;
        counter = counter
            .checked_add(1)
            .ok_or_else(|| corrupt("too many chunks"))?;
    }
    Ok(sha.finalize().into())
}

fn fill_random(buf: &mut [u8]) {
    use rand::Rng;
    rand::rng().fill_bytes(buf);
}

/// Whether the file at `path` starts with the encrypted-file header.
fn is_encrypted_file(path: &Path) -> io::Result<bool> {
    let mut f = File::open(path)?;
    let mut head = [0_u8; 8];
    Ok(read_full(&mut f, &mut head)? == head.len() && &head == MAGIC)
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(TMP_SUFFIX);
    path.with_file_name(name)
}

/// Create a file readable only by its owner, with that mode from the start:
/// writing and then chmod'ing leaves a window where it is world-readable.
fn create_private(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Replace `path` with the file at `tmp`, which must already be synced. A
/// rename within a directory is atomic, so a crash leaves the old file or the
/// new one, never half of either.
fn replace(tmp: &Path, path: &Path) -> io::Result<()> {
    std::fs::rename(tmp, path)?;
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        // So the rename itself is on disk before the old content's blocks can
        // be reused. Best effort: not every filesystem allows syncing a
        // directory, and the rename has happened either way.
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

// ── Keys and files ──────────────────────────────────────────────────────────

/// What [`AtRest::protect_recording`] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protected {
    Encrypted,
    /// Already sealed; left alone.
    Already,
}

/// What a sweep over the recordings directory did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub encrypted: usize,
    pub already: usize,
    /// Too recent to be sure nothing is still writing it; picked up next time.
    pub skipped_recent: usize,
    pub failed: usize,
}

pub struct AtRest {
    vault: Box<dyn KeyVault>,
    /// Exists once a key has been created. See [`AtRest::key`].
    marker: PathBuf,
    store_dir: PathBuf,
    key: Mutex<Option<[u8; 32]>>,
    /// One writer to the store at a time, so two saves of the same entry
    /// cannot interleave their temp files.
    store_lock: Mutex<()>,
}

impl AtRest {
    pub fn new(vault: Box<dyn KeyVault>, data_dir: &Path) -> Self {
        Self {
            vault,
            marker: data_dir.join("at-rest.marker"),
            store_dir: data_dir.join("secure"),
            key: Mutex::new(None),
            store_lock: Mutex::new(()),
        }
    }

    /// The encryption key, created on first use.
    ///
    /// Creating one is only right when nothing was ever encrypted. The marker
    /// file records that a key has existed: a keychain that is empty while the
    /// marker is there has lost the key (a reset keychain, a restore onto a
    /// new machine), and minting a fresh one would make Aria unable to open
    /// what the old one sealed, for good, when the old one might yet be
    /// restored. That case is an error the person is told about.
    pub fn key(&self) -> Result<[u8; 32], AtRestError> {
        let mut cached = self.key.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(key) = *cached {
            return Ok(key);
        }
        let unavailable = |why: String| {
            AtRestError::new(
                Code::KeyUnavailable,
                format!("The system keychain is not available, so Aria cannot encrypt or open protected data right now: {why}"),
            )
        };
        match self.vault.load().map_err(unavailable)? {
            Some(bytes) => {
                let key: [u8; 32] = bytes.try_into().map_err(|_| {
                    AtRestError::new(
                        Code::KeyLost,
                        "The encryption key in the system keychain is damaged. Aria has not replaced it, so your recordings and history are untouched.",
                    )
                })?;
                // A key without a marker is a crash between the two writes
                // below; finish it so a later loss is still recognized.
                if !self.marker.exists() {
                    let _ = self.write_marker();
                }
                *cached = Some(key);
                Ok(key)
            }
            None if self.marker.exists() => Err(AtRestError::new(
                Code::KeyLost,
                "The encryption key is missing from the system keychain, so protected recordings and history cannot be opened. Nothing has been deleted; if the key is restored they will open again.",
            )),
            None => {
                let mut key = [0_u8; 32];
                fill_random(&mut key);
                self.vault.store(&key).map_err(unavailable)?;
                self.write_marker()
                    .map_err(|e| AtRestError::io("recording that a key exists", &e))?;
                *cached = Some(key);
                Ok(key)
            }
        }
    }

    fn write_marker(&self) -> io::Result<()> {
        if let Some(dir) = self.marker.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.marker, b"1")
    }

    /// `None` when protection works; otherwise why it does not.
    pub fn problem(&self) -> Option<AtRestError> {
        self.key().err()
    }

    // ── Recordings ──

    /// Seal a finished recording in place.
    ///
    /// Writes the encrypted copy beside it, decrypts that and checks it against
    /// the original's hash, and only then renames it over the original. Until
    /// that last atomic step the plaintext is untouched, so a crash, a full
    /// disk or a failed check loses nothing. A key problem returns before
    /// anything is written, and the recording stays as it was.
    pub fn protect_recording(&self, path: &Path) -> Result<Protected, AtRestError> {
        let io_err = |e: io::Error| AtRestError::io("encrypting the recording", &e);
        if is_encrypted_file(path).map_err(io_err)? {
            return Ok(Protected::Already);
        }
        let key = self.key()?;
        let tmp = tmp_path(path);
        let result = (|| {
            let mut src = BufReader::new(File::open(path).map_err(io_err)?);
            let out = create_private(&tmp).map_err(io_err)?;
            let mut writer = BufWriter::new(out);
            let plain_hash = encrypt_stream(&key, RECORDING_CONTEXT, &mut src, &mut writer)?;
            writer.flush().map_err(io_err)?;
            writer.get_ref().sync_all().map_err(io_err)?;
            drop(writer);

            let mut sealed = BufReader::new(File::open(&tmp).map_err(io_err)?);
            let check = decrypt_stream(&key, RECORDING_CONTEXT, &mut sealed, &mut io::sink())?;
            if check != plain_hash {
                return Err(AtRestError::new(
                    Code::Corrupt,
                    "the encrypted copy did not match the recording; the original was kept",
                ));
            }
            replace(&tmp, path).map_err(io_err)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result.map(|()| Protected::Encrypted)
    }

    /// A recording's audio, decrypted in memory. A file that is not encrypted
    /// (one from before this, or written while the keychain was unreachable)
    /// is returned as it is.
    pub fn read_recording(&self, path: &Path) -> Result<Vec<u8>, AtRestError> {
        let io_err = |e: io::Error| AtRestError::io("reading the recording", &e);
        if !is_encrypted_file(path).map_err(io_err)? {
            return std::fs::read(path).map_err(io_err);
        }
        let key = self.key()?;
        let mut out = Vec::new();
        let mut src = BufReader::new(File::open(path).map_err(io_err)?);
        decrypt_stream(&key, RECORDING_CONTEXT, &mut src, &mut out)?;
        Ok(out)
    }

    /// Write a decrypted copy of a recording to `dest`: the one way plaintext
    /// leaves the app on purpose, to a place the person chose.
    pub fn export_recording(&self, path: &Path, dest: &Path) -> Result<(), AtRestError> {
        let io_err = |e: io::Error| AtRestError::io("exporting the recording", &e);
        if !is_encrypted_file(path).map_err(io_err)? {
            std::fs::copy(path, dest).map_err(io_err)?;
            return Ok(());
        }
        let key = self.key()?;
        // Beside the destination, so a failed export does not leave half a
        // file under the name the person chose.
        let tmp = tmp_path(dest);
        let result = (|| {
            let mut src = BufReader::new(File::open(path).map_err(io_err)?);
            let mut out = BufWriter::new(File::create(&tmp).map_err(io_err)?);
            decrypt_stream(&key, RECORDING_CONTEXT, &mut src, &mut out)?;
            out.flush().map_err(io_err)?;
            drop(out);
            std::fs::rename(&tmp, dest).map_err(io_err)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    /// Seal every plaintext recording in `dir`, and clear the leftovers of an
    /// interrupted run. Safe to run again at any point: sealed files are
    /// skipped, and a file is only ever replaced after its sealed copy checked
    /// out. Files younger than `min_age` are left for the next run in case a
    /// recording is still being written.
    ///
    /// Returns an error, having touched nothing, when the key is not usable.
    pub fn migrate_recordings(
        &self,
        dir: &Path,
        min_age: Duration,
    ) -> Result<MigrationReport, AtRestError> {
        let mut report = MigrationReport::default();
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            // No directory yet means no recordings.
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(report),
            Err(e) => return Err(AtRestError::io("listing the recordings", &e)),
        };
        // Before the first file, so a missing key changes nothing at all.
        self.key()?;
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let recent = meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .is_none_or(|age| age < min_age);
            if name.ends_with(TMP_SUFFIX) {
                // Only ever a copy in progress or abandoned; the original it
                // was made from is still there under its own name.
                if !recent {
                    let _ = std::fs::remove_file(&path);
                }
                continue;
            }
            if !name.ends_with(".wav") {
                continue;
            }
            if recent {
                report.skipped_recent += 1;
                continue;
            }
            match self.protect_recording(&path) {
                Ok(Protected::Encrypted) => report.encrypted += 1,
                Ok(Protected::Already) => report.already += 1,
                Err(e) => {
                    log::warn!("could not encrypt {}: {e}", path.display());
                    report.failed += 1;
                }
            }
        }
        Ok(report)
    }

    // ── The store (call history, contacts and the like) ──

    fn store_path(&self, name: &str) -> Result<PathBuf, AtRestError> {
        if !valid_store_name(name) {
            return Err(AtRestError::new(Code::Io, "not a known store entry"));
        }
        Ok(self.store_dir.join(format!("{name}.enc")))
    }

    fn store_context(name: &str) -> Vec<u8> {
        format!("store:{name}").into_bytes()
    }

    /// The value stored under `name`, or `None` if nothing was saved yet.
    pub fn store_get(&self, name: &str) -> Result<Option<String>, AtRestError> {
        let path = self.store_path(name)?;
        let _guard = self.store_lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut file = match File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(AtRestError::io("reading stored data", &e)),
        };
        // The data exists, so a missing key is loss, not a fresh start.
        let key = self.key()?;
        let mut out = Vec::new();
        decrypt_stream(&key, &Self::store_context(name), &mut file, &mut out)?;
        String::from_utf8(out)
            .map(Some)
            .map_err(|_| AtRestError::new(Code::Corrupt, "stored data is not text"))
    }

    pub fn store_set(&self, name: &str, value: &str) -> Result<(), AtRestError> {
        let path = self.store_path(name)?;
        let io_err = |e: io::Error| AtRestError::io("saving data", &e);
        let _guard = self.store_lock.lock().unwrap_or_else(|p| p.into_inner());
        let key = self.key()?;
        std::fs::create_dir_all(&self.store_dir).map_err(io_err)?;
        let context = Self::store_context(name);

        // An existing entry this key cannot open is set aside, not overwritten:
        // it may open again if the right key comes back.
        if path.exists() {
            let readable = File::open(&path)
                .ok()
                .map(|mut f| decrypt_stream(&key, &context, &mut f, &mut io::sink()).is_ok())
                .unwrap_or(false);
            if !readable {
                let stamp = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let aside = path.with_extension(format!("enc.unreadable-{stamp}"));
                std::fs::rename(&path, &aside).map_err(io_err)?;
                log::warn!(
                    "stored {name} could not be opened; kept as {}",
                    aside.display()
                );
            }
        }

        let tmp = tmp_path(&path);
        let result = (|| {
            let mut out = BufWriter::new(create_private(&tmp).map_err(io_err)?);
            encrypt_stream(&key, &context, &mut value.as_bytes(), &mut out)?;
            out.flush().map_err(io_err)?;
            out.get_ref().sync_all().map_err(io_err)?;
            drop(out);
            replace(&tmp, &path).map_err(io_err)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    pub fn store_remove(&self, name: &str) -> Result<(), AtRestError> {
        let path = self.store_path(name)?;
        let _guard = self.store_lock.lock().unwrap_or_else(|p| p.into_inner());
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(AtRestError::io("removing stored data", &e)),
        }
    }

    /// Whether a value is stored, without opening it.
    #[cfg(test)]
    fn store_has(&self, name: &str) -> bool {
        self.store_path(name).is_ok_and(|p| p.exists())
    }
}

/// The names the webview may keep in the store. A fixed list: a name becomes a
/// file name, and the webview is not trusted to choose paths.
pub const STORE_NAMES: &[&str] = &["call_history", "contacts", "sms_read"];

fn valid_store_name(name: &str) -> bool {
    STORE_NAMES.contains(&name)
}

// ── The app's instance ──────────────────────────────────────────────────────

static GLOBAL: OnceLock<AtRest> = OnceLock::new();

/// Install the app's instance. Only the first call counts.
pub fn init(at_rest: AtRest) {
    let _ = GLOBAL.set(at_rest);
}

/// The app's instance, once startup has installed it.
pub fn global() -> Option<&'static AtRest> {
    GLOBAL.get()
}

/// Seal a recording that was just closed, if protection is set up.
///
/// A failure keeps the plaintext and says so in the log: losing a call's
/// recording to a keychain hiccup is worse than leaving it for the next
/// launch's sweep to seal.
pub fn protect_new_recording(path: &Path) {
    let Some(at_rest) = global() else { return };
    if let Err(e) = at_rest.protect_recording(path) {
        log::warn!(
            "recording {} was left unencrypted for now ({e}); it will be retried at the next launch",
            path.display()
        );
    }
}

/// A recording's audio for a reader that wants WAV bytes, decrypting if it
/// has to. Without an installed instance (tests, early startup) it is a plain
/// read, which is also what an unencrypted file gets.
#[cfg(feature = "ai")]
pub fn read_recording_bytes(path: &Path) -> Result<Vec<u8>, String> {
    match global() {
        Some(at_rest) => at_rest.read_recording(path).map_err(String::from),
        None => std::fs::read(path).map_err(|e| format!("{}: {e}", path.display())),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;

    /// A scratch directory removed when it goes out of scope.
    pub(crate) struct TempDir(PathBuf);

    impl TempDir {
        pub(crate) fn new() -> Self {
            let p = std::env::temp_dir()
                .join(format!("aria-at-rest-{}", uuid::Uuid::new_v4().simple()));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A keychain in memory that can be emptied or made unreachable.
    #[derive(Clone, Default)]
    pub(crate) struct FakeVault {
        key: Arc<Mutex<Option<Vec<u8>>>>,
        down: Arc<Mutex<bool>>,
    }

    impl FakeVault {
        fn lose_key(&self) {
            *self.key.lock().unwrap() = None;
        }
        fn set_down(&self, down: bool) {
            *self.down.lock().unwrap() = down;
        }
        fn has_key(&self) -> bool {
            self.key.lock().unwrap().is_some()
        }
    }

    impl KeyVault for FakeVault {
        fn load(&self) -> Result<Option<Vec<u8>>, String> {
            if *self.down.lock().unwrap() {
                return Err("locked".into());
            }
            Ok(self.key.lock().unwrap().clone())
        }
        fn store(&self, key: &[u8]) -> Result<(), String> {
            if *self.down.lock().unwrap() {
                return Err("locked".into());
            }
            *self.key.lock().unwrap() = Some(key.to_vec());
            Ok(())
        }
    }

    fn setup() -> (TempDir, FakeVault, AtRest) {
        let dir = TempDir::new();
        let vault = FakeVault::default();
        let at_rest = AtRest::new(Box::new(vault.clone()), dir.path());
        (dir, vault, at_rest)
    }

    /// A fresh instance over the same vault and directory: the next launch.
    fn relaunch(dir: &TempDir, vault: &FakeVault) -> AtRest {
        AtRest::new(Box::new(vault.clone()), dir.path())
    }

    fn wav(len: usize) -> Vec<u8> {
        let mut bytes = b"RIFF....WAVEfmt ".to_vec();
        bytes.extend((0..len).map(|i| (i % 251) as u8));
        bytes
    }

    fn write_old(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap();
        // Old enough that a sweep treats it as finished.
        let old = SystemTime::now() - Duration::from_secs(3600);
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    fn seal(key: &[u8; 32], ctx: &[u8], chunk: usize, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        encrypt_stream_with(key, ctx, chunk, &mut &data[..], &mut out).unwrap();
        out
    }

    fn open(key: &[u8; 32], ctx: &[u8], sealed: &[u8]) -> Result<Vec<u8>, AtRestError> {
        let mut out = Vec::new();
        decrypt_stream(key, ctx, &mut &sealed[..], &mut out).map(|_| out)
    }

    // ── format ──

    #[test]
    fn data_round_trips_whatever_its_length_against_the_chunk_size() {
        let key = [7_u8; 32];
        for len in [0, 1, 15, 16, 17, 31, 32, 33, 100] {
            let data: Vec<u8> = (0..len as u8).collect();
            let sealed = seal(&key, b"c", 16, &data);
            assert_eq!(open(&key, b"c", &sealed).unwrap(), data, "len {len}");
        }
    }

    #[test]
    fn sealed_data_does_not_contain_the_plaintext() {
        let key = [7_u8; 32];
        let data = b"caller +15551234567 said something private".to_vec();
        let sealed = seal(&key, b"c", CHUNK, &data);
        assert!(!sealed.windows(10).any(|w| w == &data[..10]));
        assert!(sealed.starts_with(MAGIC));
    }

    #[test]
    fn every_file_gets_its_own_nonce_prefix() {
        let key = [7_u8; 32];
        let a = seal(&key, b"c", CHUNK, b"same");
        let b = seal(&key, b"c", CHUNK, b"same");
        assert_ne!(a, b);
    }

    #[test]
    fn a_different_key_does_not_open_it() {
        let sealed = seal(&[1; 32], b"c", 16, b"secret");
        let err = open(&[2; 32], b"c", &sealed).unwrap_err();
        assert_eq!(err.code, Code::Corrupt);
    }

    #[test]
    fn a_different_context_does_not_open_it() {
        let sealed = seal(&[1; 32], b"store:contacts", 16, b"secret");
        assert!(open(&[1; 32], b"store:call_history", &sealed).is_err());
    }

    #[test]
    fn a_flipped_byte_is_detected() {
        let key = [1_u8; 32];
        let mut sealed = seal(&key, b"c", 16, &[9_u8; 50]);
        let mid = HEADER + 20;
        sealed[mid] ^= 1;
        assert_eq!(open(&key, b"c", &sealed).unwrap_err().code, Code::Corrupt);
    }

    #[test]
    fn a_file_cut_at_a_chunk_boundary_is_an_error_not_a_shorter_file() {
        let key = [1_u8; 32];
        let sealed = seal(&key, b"c", 16, &[9_u8; 64]);
        // Keep the header and the first two whole sealed chunks.
        let cut = &sealed[..HEADER + 2 * (16 + TAG)];
        assert_eq!(open(&key, b"c", cut).unwrap_err().code, Code::Corrupt);
    }

    #[test]
    fn swapped_chunks_are_detected() {
        let key = [1_u8; 32];
        let mut sealed = seal(&key, b"c", 16, &[9_u8; 64]);
        let c = 16 + TAG;
        let (a, b) = (HEADER, HEADER + c);
        let first = sealed[a..a + c].to_vec();
        let second = sealed[b..b + c].to_vec();
        sealed[a..a + c].copy_from_slice(&second);
        sealed[b..b + c].copy_from_slice(&first);
        assert!(open(&key, b"c", &sealed).is_err());
    }

    #[test]
    fn a_plain_file_is_not_mistaken_for_a_sealed_one() {
        assert_eq!(
            open(&[1; 32], b"c", &wav(100)).unwrap_err().code,
            Code::Corrupt
        );
    }

    #[test]
    fn a_header_claiming_a_huge_chunk_is_refused() {
        let key = [1_u8; 32];
        let mut sealed = seal(&key, b"c", 16, b"x");
        sealed[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(open(&key, b"c", &sealed).unwrap_err().code, Code::Corrupt);
    }

    // ── key handling ──

    #[test]
    fn the_key_is_created_once_and_reused_across_launches() {
        let (dir, vault, at_rest) = setup();
        let first = at_rest.key().unwrap();
        assert!(vault.has_key());
        let second = relaunch(&dir, &vault).key().unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn a_lost_key_is_reported_and_never_replaced() {
        let (dir, vault, at_rest) = setup();
        at_rest.key().unwrap();
        vault.lose_key();
        let err = relaunch(&dir, &vault).key().unwrap_err();
        assert_eq!(err.code, Code::KeyLost);
        assert!(
            !vault.has_key(),
            "a new key must not be generated over lost data"
        );
    }

    #[test]
    fn an_unreachable_keychain_is_reported_as_unavailable_not_lost() {
        let (dir, vault, at_rest) = setup();
        at_rest.key().unwrap();
        vault.set_down(true);
        let err = relaunch(&dir, &vault).key().unwrap_err();
        assert_eq!(err.code, Code::KeyUnavailable);
        vault.set_down(false);
        assert!(
            relaunch(&dir, &vault).key().is_ok(),
            "it recovers when the keychain does"
        );
    }

    #[test]
    fn a_first_run_with_the_keychain_down_creates_nothing() {
        let (dir, vault, at_rest) = setup();
        vault.set_down(true);
        assert_eq!(at_rest.key().unwrap_err().code, Code::KeyUnavailable);
        assert!(!dir.path().join("at-rest.marker").exists());
    }

    #[test]
    fn a_damaged_key_is_not_overwritten() {
        let (dir, vault, at_rest) = setup();
        at_rest.key().unwrap();
        *vault.key.lock().unwrap() = Some(vec![1, 2, 3]);
        let err = relaunch(&dir, &vault).key().unwrap_err();
        assert_eq!(err.code, Code::KeyLost);
        assert_eq!(vault.key.lock().unwrap().clone(), Some(vec![1, 2, 3]));
    }

    // ── recordings ──

    #[test]
    fn a_finished_recording_is_sealed_in_place_and_reads_back() {
        let (dir, _v, at_rest) = setup();
        let path = dir.path().join("call.wav");
        let audio = wav(200_000);
        std::fs::write(&path, &audio).unwrap();

        assert_eq!(
            at_rest.protect_recording(&path).unwrap(),
            Protected::Encrypted
        );

        let on_disk = std::fs::read(&path).unwrap();
        assert!(on_disk.starts_with(MAGIC));
        assert!(!on_disk.windows(16).any(|w| w == &audio[..16]));
        assert_eq!(at_rest.read_recording(&path).unwrap(), audio);
        assert!(!tmp_path(&path).exists());
    }

    #[test]
    fn sealing_twice_is_a_no_op() {
        let (dir, _v, at_rest) = setup();
        let path = dir.path().join("call.wav");
        std::fs::write(&path, wav(1000)).unwrap();
        at_rest.protect_recording(&path).unwrap();
        let once = std::fs::read(&path).unwrap();
        assert_eq!(
            at_rest.protect_recording(&path).unwrap(),
            Protected::Already
        );
        assert_eq!(std::fs::read(&path).unwrap(), once);
    }

    #[test]
    fn an_unencrypted_recording_still_reads_back() {
        let (dir, _v, at_rest) = setup();
        let path = dir.path().join("old.wav");
        std::fs::write(&path, wav(500)).unwrap();
        assert_eq!(at_rest.read_recording(&path).unwrap(), wav(500));
    }

    #[test]
    fn with_the_key_lost_the_recording_is_left_exactly_as_it_was() {
        let (dir, vault, at_rest) = setup();
        let path = dir.path().join("call.wav");
        std::fs::write(&path, wav(500)).unwrap();
        at_rest.key().unwrap();
        vault.lose_key();
        let at_rest = relaunch(&dir, &vault);

        assert_eq!(
            at_rest.protect_recording(&path).unwrap_err().code,
            Code::KeyLost
        );
        assert_eq!(std::fs::read(&path).unwrap(), wav(500));
        assert!(!tmp_path(&path).exists());
    }

    #[test]
    fn a_sealed_recording_with_the_key_lost_says_so_and_is_kept() {
        let (dir, vault, at_rest) = setup();
        let path = dir.path().join("call.wav");
        std::fs::write(&path, wav(500)).unwrap();
        at_rest.protect_recording(&path).unwrap();
        let sealed = std::fs::read(&path).unwrap();
        vault.lose_key();
        let at_rest = relaunch(&dir, &vault);

        assert_eq!(
            at_rest.read_recording(&path).unwrap_err().code,
            Code::KeyLost
        );
        assert_eq!(std::fs::read(&path).unwrap(), sealed);
    }

    #[test]
    fn export_writes_plaintext_only_where_asked() {
        let (dir, _v, at_rest) = setup();
        let path = dir.path().join("call.wav");
        let audio = wav(70_000);
        std::fs::write(&path, &audio).unwrap();
        at_rest.protect_recording(&path).unwrap();

        let dest = dir.path().join("exported.wav");
        at_rest.export_recording(&path, &dest).unwrap();

        assert_eq!(std::fs::read(&dest).unwrap(), audio);
        assert!(
            std::fs::read(&path).unwrap().starts_with(MAGIC),
            "the stored copy stays sealed"
        );
        assert!(!tmp_path(&dest).exists());
    }

    #[test]
    fn a_failed_export_leaves_nothing_behind() {
        let (dir, vault, at_rest) = setup();
        let path = dir.path().join("call.wav");
        std::fs::write(&path, wav(500)).unwrap();
        at_rest.protect_recording(&path).unwrap();
        vault.lose_key();
        let at_rest = relaunch(&dir, &vault);

        let dest = dir.path().join("exported.wav");
        assert!(at_rest.export_recording(&path, &dest).is_err());
        assert!(!dest.exists());
        assert!(!tmp_path(&dest).exists());
    }

    // ── migration ──

    #[test]
    fn migration_seals_plaintext_recordings_and_leaves_other_files_alone() {
        let (dir, _v, at_rest) = setup();
        let rec = dir.path().join("rec");
        std::fs::create_dir(&rec).unwrap();
        write_old(&rec.join("a.wav"), &wav(300));
        write_old(&rec.join("B.WAV"), &wav(400));
        write_old(&rec.join("notes.txt"), b"hello");

        let report = at_rest
            .migrate_recordings(&rec, Duration::from_secs(60))
            .unwrap();

        assert_eq!(report.encrypted, 2);
        assert_eq!(report.failed, 0);
        assert_eq!(
            at_rest.read_recording(&rec.join("a.wav")).unwrap(),
            wav(300)
        );
        assert_eq!(
            at_rest.read_recording(&rec.join("B.WAV")).unwrap(),
            wav(400)
        );
        assert_eq!(std::fs::read(rec.join("notes.txt")).unwrap(), b"hello");
    }

    #[test]
    fn migration_is_idempotent() {
        let (dir, _v, at_rest) = setup();
        let rec = dir.path().join("rec");
        std::fs::create_dir(&rec).unwrap();
        write_old(&rec.join("a.wav"), &wav(300));

        at_rest.migrate_recordings(&rec, Duration::ZERO).unwrap();
        let sealed = std::fs::read(rec.join("a.wav")).unwrap();
        let again = at_rest.migrate_recordings(&rec, Duration::ZERO).unwrap();

        assert_eq!((again.encrypted, again.already), (0, 1));
        assert_eq!(std::fs::read(rec.join("a.wav")).unwrap(), sealed);
    }

    #[test]
    fn migration_leaves_a_file_that_may_still_be_written() {
        let (dir, _v, at_rest) = setup();
        let rec = dir.path().join("rec");
        std::fs::create_dir(&rec).unwrap();
        std::fs::write(rec.join("live.wav"), wav(300)).unwrap();

        let report = at_rest
            .migrate_recordings(&rec, Duration::from_secs(60))
            .unwrap();

        assert_eq!((report.encrypted, report.skipped_recent), (0, 1));
        assert_eq!(std::fs::read(rec.join("live.wav")).unwrap(), wav(300));
    }

    #[test]
    fn migration_after_a_crash_keeps_the_original_and_clears_the_leftover() {
        let (dir, _v, at_rest) = setup();
        let rec = dir.path().join("rec");
        std::fs::create_dir(&rec).unwrap();
        write_old(&rec.join("a.wav"), &wav(300));
        // What an interrupted run leaves: half an encrypted copy beside the
        // intact original.
        write_old(&tmp_path(&rec.join("a.wav")), b"ARIAENC1 half a copy");

        let report = at_rest
            .migrate_recordings(&rec, Duration::from_secs(60))
            .unwrap();

        assert_eq!(report.encrypted, 1);
        assert!(!tmp_path(&rec.join("a.wav")).exists());
        assert_eq!(
            at_rest.read_recording(&rec.join("a.wav")).unwrap(),
            wav(300)
        );
    }

    #[test]
    fn migration_with_no_usable_key_changes_nothing() {
        let (dir, vault, at_rest) = setup();
        let rec = dir.path().join("rec");
        std::fs::create_dir(&rec).unwrap();
        write_old(&rec.join("a.wav"), &wav(300));
        at_rest.key().unwrap();
        vault.lose_key();
        let at_rest = relaunch(&dir, &vault);

        let err = at_rest
            .migrate_recordings(&rec, Duration::ZERO)
            .unwrap_err();

        assert_eq!(err.code, Code::KeyLost);
        assert_eq!(std::fs::read(rec.join("a.wav")).unwrap(), wav(300));
    }

    #[test]
    fn migration_of_a_directory_that_does_not_exist_is_empty_not_an_error() {
        let (dir, _v, at_rest) = setup();
        let report = at_rest
            .migrate_recordings(&dir.path().join("nope"), Duration::ZERO)
            .unwrap();
        assert_eq!(report, MigrationReport::default());
    }

    // ── store ──

    #[test]
    fn a_stored_value_round_trips_and_is_not_plaintext_on_disk() {
        let (dir, _v, at_rest) = setup();
        at_rest
            .store_set("contacts", r#"[{"name":"Alice","phone":"+15551234567"}]"#)
            .unwrap();

        assert_eq!(
            at_rest.store_get("contacts").unwrap().as_deref(),
            Some(r#"[{"name":"Alice","phone":"+15551234567"}]"#)
        );
        let raw = std::fs::read(dir.path().join("secure/contacts.enc")).unwrap();
        assert!(!raw.windows(5).any(|w| w == b"Alice"));
    }

    #[test]
    fn a_missing_entry_is_none_and_does_not_create_a_key() {
        let (_d, vault, at_rest) = setup();
        assert_eq!(at_rest.store_get("contacts").unwrap(), None);
        assert!(!vault.has_key());
    }

    #[test]
    fn a_later_save_replaces_an_earlier_one_and_remove_deletes_it() {
        let (_d, _v, at_rest) = setup();
        at_rest.store_set("call_history", "[1]").unwrap();
        at_rest.store_set("call_history", "[1,2]").unwrap();
        assert_eq!(
            at_rest.store_get("call_history").unwrap().as_deref(),
            Some("[1,2]")
        );
        at_rest.store_remove("call_history").unwrap();
        assert!(!at_rest.store_has("call_history"));
        at_rest.store_remove("call_history").unwrap();
    }

    #[test]
    fn only_the_known_names_are_accepted() {
        let (_d, _v, at_rest) = setup();
        for bad in ["../x", "contacts/../x", "", "other", "contacts.enc"] {
            assert!(at_rest.store_set(bad, "x").is_err(), "{bad}");
            assert!(at_rest.store_get(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_stored_value_with_the_key_lost_is_an_error_and_stays_on_disk() {
        let (dir, vault, at_rest) = setup();
        at_rest.store_set("contacts", "[1]").unwrap();
        vault.lose_key();
        let at_rest = relaunch(&dir, &vault);

        assert_eq!(
            at_rest.store_get("contacts").unwrap_err().code,
            Code::KeyLost
        );
        assert_eq!(
            at_rest.store_set("contacts", "[2]").unwrap_err().code,
            Code::KeyLost
        );
        assert!(dir.path().join("secure/contacts.enc").exists());
    }

    #[test]
    fn an_entry_sealed_under_another_key_is_set_aside_not_overwritten() {
        let (dir, vault, at_rest) = setup();
        at_rest.store_set("contacts", "[1]").unwrap();
        let original = std::fs::read(dir.path().join("secure/contacts.enc")).unwrap();
        // A different key now: the keychain item was recreated.
        *vault.key.lock().unwrap() = Some(vec![5; 32]);
        let at_rest = relaunch(&dir, &vault);

        assert_eq!(
            at_rest.store_get("contacts").unwrap_err().code,
            Code::Corrupt
        );
        at_rest.store_set("contacts", "[2]").unwrap();

        assert_eq!(
            at_rest.store_get("contacts").unwrap().as_deref(),
            Some("[2]")
        );
        let aside: Vec<_> = std::fs::read_dir(dir.path().join("secure"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("unreadable"))
            .collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(aside[0].path()).unwrap(), original);
    }

    #[test]
    fn one_entry_cannot_be_passed_off_as_another() {
        let (dir, _v, at_rest) = setup();
        at_rest.store_set("contacts", "[1]").unwrap();
        std::fs::copy(
            dir.path().join("secure/contacts.enc"),
            dir.path().join("secure/call_history.enc"),
        )
        .unwrap();
        assert_eq!(
            at_rest.store_get("call_history").unwrap_err().code,
            Code::Corrupt
        );
    }

    #[test]
    fn a_failed_save_leaves_the_previous_value() {
        let (dir, vault, at_rest) = setup();
        at_rest.store_set("contacts", "[1]").unwrap();
        vault.set_down(true);
        // Cached key still works, so force the failure by a fresh instance.
        let at_rest = relaunch(&dir, &vault);
        assert!(at_rest.store_set("contacts", "[2]").is_err());
        vault.set_down(false);
        assert_eq!(
            at_rest.store_get("contacts").unwrap().as_deref(),
            Some("[1]")
        );
    }

    #[test]
    fn a_stored_file_is_owner_only() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let (dir, _v, at_rest) = setup();
            at_rest.store_set("contacts", "[1]").unwrap();
            let mode = std::fs::metadata(dir.path().join("secure/contacts.enc"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0);
        }
    }
}
