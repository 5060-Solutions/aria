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
//! Only the long-lived key cache is locked out of swap. Short-lived key
//! copies, decrypted data and hibernation images still need OS protection.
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
use zeroize::{Zeroize, Zeroizing};

/// First bytes of every encrypted file. A WAV starts with `RIFF`, so this
/// cannot be mistaken for one, which is how readers tell the two apart.
const MAGIC: &[u8; 8] = b"ARIAENC2";
/// The first format, whose header had no identity: its context was a constant
/// kept only in the authenticated data. Still readable, and rewritten as the
/// current format the first time a recording is opened.
const MAGIC_V1: &[u8; 8] = b"ARIAENC1";
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
const PREFIX: usize = 7;
/// Magic, chunk size and nonce prefix: all there is to a version 1 header.
const HEADER_V1: usize = 8 + 4 + PREFIX;
/// Version 2 adds a two-byte length and then the identity (the context).
const FIXED: usize = HEADER_V1 + 2;
const MAX_ID: usize = 1024;
/// A header claiming a larger chunk is damaged or hostile; refusing it keeps a
/// bad file from asking for gigabytes of buffer.
const MAX_CHUNK: usize = 16 * 1024 * 1024;

/// What version 1 recordings were sealed under, for every file alike.
const LEGACY_RECORDING_CONTEXT: &[u8] = b"recording";

/// A recording's identity: its file name. Written into the header, which is
/// authenticated, and checked against the name the file has when it is opened,
/// so a sealed recording copied over another one no longer opens.
fn recording_context(path: &Path) -> Vec<u8> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!("recording:{name}").into_bytes()
}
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

/// Seals what is written to it, chunk by chunk, to `out`. One chunk is held
/// back until more data arrives (or `finish`), which is how the last chunk is
/// known to be last.
struct Sealer<'a, W: Write> {
    cipher: Aes256Gcm,
    prefix: [u8; PREFIX],
    aad: Vec<u8>,
    chunk: usize,
    buf: Vec<u8>,
    counter: u32,
    sha: Sha256,
    out: &'a mut W,
}

impl<'a, W: Write> Sealer<'a, W> {
    fn new(
        key: &[u8; 32],
        context: &[u8],
        chunk: usize,
        out: &'a mut W,
    ) -> Result<Self, AtRestError> {
        let io_err = |e: io::Error| AtRestError::io("encrypting", &e);
        if context.len() > MAX_ID {
            return Err(AtRestError::new(Code::Io, "identity too long"));
        }
        let mut prefix = [0_u8; PREFIX];
        fill_random(&mut prefix);
        let mut header = Vec::with_capacity(FIXED + context.len());
        header.extend_from_slice(MAGIC);
        header.extend_from_slice(&(chunk as u32).to_be_bytes());
        header.extend_from_slice(&prefix);
        header.extend_from_slice(&(context.len() as u16).to_be_bytes());
        header.extend_from_slice(context);
        out.write_all(&header).map_err(io_err)?;
        Ok(Self {
            cipher: cipher(key),
            prefix,
            // The whole header, identity included, is authenticated.
            aad: header,
            chunk,
            buf: Vec::new(),
            counter: 0,
            sha: Sha256::new(),
            out,
        })
    }

    fn seal(&mut self, plain: &[u8], last: bool) -> io::Result<()> {
        self.sha.update(plain);
        let sealed = self
            .cipher
            .encrypt(
                &nonce(&self.prefix, self.counter, last),
                Payload {
                    msg: plain,
                    aad: &self.aad,
                },
            )
            .map_err(|_| io::Error::other("encryption failed"))?;
        self.out.write_all(&sealed)?;
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or_else(|| io::Error::other("file too large to encrypt"))?;
        Ok(())
    }

    /// Seal what is left as the last chunk and return the hash of everything.
    fn finish(mut self) -> Result<[u8; 32], AtRestError> {
        let rest = std::mem::take(&mut self.buf);
        self.seal(&rest, true)
            .map_err(|e| AtRestError::io("encrypting", &e))?;
        Ok(self.sha.finalize().into())
    }
}

impl<W: Write> Write for Sealer<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        // Strictly more than a chunk: the last chunk may be a full one.
        while self.buf.len() > self.chunk {
            let rest = self.buf.split_off(self.chunk);
            let head = std::mem::replace(&mut self.buf, rest);
            self.seal(&head, false)?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encrypt_stream_with(
    key: &[u8; 32],
    context: &[u8],
    chunk: usize,
    input: &mut impl Read,
    output: &mut impl Write,
) -> Result<[u8; 32], AtRestError> {
    let mut sealer = Sealer::new(key, context, chunk, output)?;
    let mut buf = vec![0_u8; chunk];
    loop {
        let n = read_full(input, &mut buf).map_err(|e| AtRestError::io("encrypting", &e))?;
        sealer
            .write_all(&buf[..n])
            .map_err(|e| AtRestError::io("encrypting", &e))?;
        if n < chunk {
            break;
        }
    }
    sealer.finish()
}

fn encrypt_stream(
    key: &[u8; 32],
    context: &[u8],
    input: &mut impl Read,
    output: &mut impl Write,
) -> Result<[u8; 32], AtRestError> {
    encrypt_stream_with(key, context, CHUNK, input, output)
}

fn corrupt(why: &str) -> AtRestError {
    AtRestError::new(
        Code::Corrupt,
        format!("encrypted data cannot be read ({why}): it is damaged or was sealed with a different key"),
    )
}

/// What the start of a sealed file says, once checked.
struct Header {
    /// Bytes before the first chunk.
    len: usize,
    chunk: usize,
    prefix: [u8; PREFIX],
    /// The authenticated data every chunk was sealed with.
    aad: Vec<u8>,
}

/// Read and check a header. `context` is the identity the file must carry;
/// `legacy` is the constant a version 1 file was sealed under, which that
/// format never stored.
fn read_header(
    input: &mut impl Read,
    context: &[u8],
    legacy: &[u8],
) -> Result<Header, AtRestError> {
    let io_err = |e: io::Error| AtRestError::io("decrypting", &e);
    let mut raw = vec![0_u8; HEADER_V1];
    if read_full(input, &mut raw).map_err(io_err)? < HEADER_V1 {
        return Err(corrupt("no header"));
    }
    let v1 = &raw[..8] == MAGIC_V1;
    if !v1 && &raw[..8] != MAGIC {
        return Err(corrupt("no header"));
    }
    let chunk = u32::from_be_bytes(raw[8..12].try_into().expect("4 bytes")) as usize;
    if chunk == 0 || chunk > MAX_CHUNK {
        return Err(corrupt("bad chunk size"));
    }
    let mut prefix = [0_u8; PREFIX];
    prefix.copy_from_slice(&raw[12..HEADER_V1]);
    if v1 {
        let mut aad = raw;
        aad.extend_from_slice(legacy);
        return Ok(Header {
            len: HEADER_V1,
            chunk,
            prefix,
            aad,
        });
    }
    let mut id_len = [0_u8; 2];
    if read_full(input, &mut id_len).map_err(io_err)? < 2 {
        return Err(corrupt("no header"));
    }
    let id_len = u16::from_be_bytes(id_len) as usize;
    if id_len > MAX_ID {
        return Err(corrupt("bad identity"));
    }
    let mut id = vec![0_u8; id_len];
    if read_full(input, &mut id).map_err(io_err)? < id_len {
        return Err(corrupt("no header"));
    }
    // The identity is authenticated with the rest of the header, so it cannot
    // be edited; and it must be this file's own, which is what stops a sealed
    // file from being copied over another and still opening.
    if id != context {
        return Err(corrupt("sealed for a different item"));
    }
    raw.extend_from_slice(&(id_len as u16).to_be_bytes());
    raw.extend_from_slice(&id);
    Ok(Header {
        len: FIXED + id_len,
        chunk,
        prefix,
        aad: raw,
    })
}

fn decrypt_stream(
    key: &[u8; 32],
    context: &[u8],
    input: &mut impl Read,
    output: &mut impl Write,
) -> Result<[u8; 32], AtRestError> {
    decrypt_stream_legacy(key, context, context, input, output)
}

fn decrypt_stream_legacy(
    key: &[u8; 32],
    context: &[u8],
    legacy: &[u8],
    input: &mut impl Read,
    output: &mut impl Write,
) -> Result<[u8; 32], AtRestError> {
    let io_err = |e: io::Error| AtRestError::io("decrypting", &e);
    let header = read_header(input, context, legacy)?;

    let cipher = cipher(key);
    let mut sha = Sha256::new();
    let sealed_len = header.chunk + TAG;
    let mut cur = vec![0_u8; sealed_len];
    let mut next = vec![0_u8; sealed_len];
    let mut n = read_full(input, &mut cur).map_err(io_err)?;
    let mut counter = 0_u32;
    loop {
        let m = read_full(input, &mut next).map_err(io_err)?;
        let last = m == 0;
        let plain = cipher
            .decrypt(
                &nonce(&header.prefix, counter, last),
                Payload {
                    msg: &cur[..n],
                    aad: &header.aad,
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

/// A sealed file opened for reading any part of it, without reading the rest.
///
/// Every chunk is sealed on its own at a known offset, so a range of the
/// audio costs the chunks it touches and no more: what is held in memory is
/// the range asked for and one chunk, however long the recording is.
pub struct SealedReader {
    file: File,
    cipher: Aes256Gcm,
    header: Header,
    chunks: u64,
    plain_len: u64,
}

impl SealedReader {
    fn open(
        key: &[u8; 32],
        mut file: File,
        context: &[u8],
        legacy: &[u8],
    ) -> Result<Self, AtRestError> {
        let io_err = |e: io::Error| AtRestError::io("reading the recording", &e);
        let file_len = file.metadata().map_err(io_err)?.len();
        let header = read_header(&mut file, context, legacy)?;
        let body = file_len.saturating_sub(header.len as u64);
        let sealed = (header.chunk + TAG) as u64;
        let chunks = body.div_ceil(sealed).max(1);
        // The last chunk is the only one that can be short, and even an empty
        // one carries its tag.
        let tail = body.saturating_sub((chunks - 1) * sealed);
        if tail < TAG as u64 {
            return Err(corrupt("truncated"));
        }
        let plain_len = body - chunks * TAG as u64;
        Ok(Self {
            file,
            cipher: cipher(key),
            header,
            chunks,
            plain_len,
        })
    }

    /// The length of the audio once decrypted.
    pub fn len(&self) -> u64 {
        self.plain_len
    }

    fn read_range(&mut self, start: u64, len: usize) -> Result<Vec<u8>, AtRestError> {
        use std::io::{Seek, SeekFrom};
        let io_err = |e: io::Error| AtRestError::io("reading the recording", &e);
        let end = start.saturating_add(len as u64).min(self.plain_len);
        if start >= end {
            return Ok(Vec::new());
        }
        let chunk = self.header.chunk as u64;
        let sealed = chunk + TAG as u64;
        let mut out = Vec::with_capacity((end - start) as usize);
        let mut buf = vec![0_u8; sealed as usize];
        for index in (start / chunk)..=((end - 1) / chunk) {
            self.file
                .seek(SeekFrom::Start(self.header.len as u64 + index * sealed))
                .map_err(io_err)?;
            let n = read_full(&mut self.file, &mut buf).map_err(io_err)?;
            let last = index + 1 == self.chunks;
            let counter = u32::try_from(index).map_err(|_| corrupt("too many chunks"))?;
            let plain = self
                .cipher
                .decrypt(
                    &nonce(&self.header.prefix, counter, last),
                    Payload {
                        msg: &buf[..n],
                        aad: &self.header.aad,
                    },
                )
                .map_err(|_| corrupt("authentication failed"))?;
            let from = start.saturating_sub(index * chunk) as usize;
            let to = ((end - index * chunk) as usize).min(plain.len());
            out.extend_from_slice(&plain[from.min(to)..to]);
        }
        Ok(out)
    }
}

fn fill_random(buf: &mut [u8]) {
    use rand::Rng;
    rand::rng().fill_bytes(buf);
}

/// Whether the file at `path` starts with the encrypted-file header.
fn is_encrypted_file(path: &Path) -> io::Result<bool> {
    let mut f = File::open(path)?;
    let mut head = [0_u8; 8];
    Ok(read_full(&mut f, &mut head)? == head.len() && (&head == MAGIC || &head == MAGIC_V1))
}

/// Whether the file is sealed in the first format, which has to be rewritten.
fn is_v1_file(path: &Path) -> io::Result<bool> {
    let mut f = File::open(path)?;
    let mut head = [0_u8; 8];
    Ok(read_full(&mut f, &mut head)? == head.len() && &head == MAGIC_V1)
}

/// A name for the copy in progress that nothing else is using: a sweep and a
/// save working on the same file would otherwise write the same temp file.
fn tmp_path(path: &Path) -> PathBuf {
    let mut unique = [0_u8; 6];
    fill_random(&mut unique);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(
        ".{}{TMP_SUFFIX}",
        unique
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ));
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

/// Finish a sealed copy written to `tmp`: decrypt it, check it against the hash
/// of what went in, and only then rename it over `path`. Whatever happens the
/// temp file is gone afterwards, and `path` is either untouched or replaced
/// by a copy that was proven to open.
fn commit_sealed(
    key: &[u8; 32],
    context: &[u8],
    legacy: &[u8],
    tmp: &Path,
    path: &Path,
    written: Result<[u8; 32], AtRestError>,
) -> Result<(), AtRestError> {
    let io_err = |e: io::Error| AtRestError::io("encrypting the recording", &e);
    let result = (|| {
        let expected = written?;
        let mut sealed = BufReader::new(File::open(tmp).map_err(io_err)?);
        let check = decrypt_stream_legacy(key, context, legacy, &mut sealed, &mut io::sink())?;
        if check != expected {
            return Err(AtRestError::new(
                Code::Corrupt,
                "the encrypted copy did not match the recording; the original was kept",
            ));
        }
        replace(tmp, path).map_err(io_err)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

/// A recording that is not sealed, opened for reading by range. For when no
/// instance is installed (tests, early startup).
pub fn open_plain(path: &Path) -> Result<RecordingReader, AtRestError> {
    let io_err = |e: io::Error| AtRestError::io("reading the recording", &e);
    let file = File::open(path).map_err(io_err)?;
    let len = file.metadata().map_err(io_err)?.len();
    Ok(RecordingReader::Plain { file, len })
}

/// A recording open for reading by byte range, sealed or not.
pub enum RecordingReader {
    Plain { file: File, len: u64 },
    Sealed(Box<SealedReader>),
}

impl RecordingReader {
    /// The audio's length in bytes.
    pub fn len(&self) -> u64 {
        match self {
            Self::Plain { len, .. } => *len,
            Self::Sealed(s) => s.len(),
        }
    }

    /// Up to `len` bytes of the audio from `start`; fewer at the end, none past it.
    pub fn read_range(&mut self, start: u64, len: usize) -> Result<Vec<u8>, AtRestError> {
        use std::io::{Seek, SeekFrom};
        match self {
            Self::Sealed(s) => s.read_range(start, len),
            Self::Plain { file, len: total } => {
                let io_err = |e: io::Error| AtRestError::io("reading the recording", &e);
                let end = start.saturating_add(len as u64).min(*total);
                if start >= end {
                    return Ok(Vec::new());
                }
                let mut out = vec![0_u8; (end - start) as usize];
                file.seek(SeekFrom::Start(start)).map_err(io_err)?;
                let n = read_full(file, &mut out).map_err(io_err)?;
                out.truncate(n);
                Ok(out)
            }
        }
    }
}

/// What is known about one stored entry, without treating a failed read as a
/// failed decryption: only a definite authentication failure makes an entry
/// "unreadable", because only that says the bytes are not ours to open.
enum EntryState {
    Missing,
    Readable,
    Unreadable(AtRestError),
    /// Could not be read for some other reason (the disk, a permission).
    Error(AtRestError),
}

fn store_entry_state(key: &[u8; 32], name: &str, path: &Path) -> EntryState {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return EntryState::Missing,
        Err(e) => return EntryState::Error(AtRestError::io("reading stored data", &e)),
    };
    match decrypt_stream(
        key,
        &AtRest::store_context(name),
        &mut file,
        &mut io::sink(),
    ) {
        Ok(_) => EntryState::Readable,
        Err(e) if e.code == Code::Corrupt => EntryState::Unreadable(e),
        Err(e) => EntryState::Error(e),
    }
}

fn unix_stamp() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ── Keys and files ──────────────────────────────────────────────────────────

/// What [`AtRest::protect_recording`] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protected {
    Encrypted,
    /// Already sealed; left alone.
    Already,
}

/// What [`AtRest::start_fresh`] moved aside.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FreshReport {
    pub store_entries: usize,
    pub recordings: usize,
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

/// Reserve a full, private page inside a stable allocation. Page locks do
/// not stack on every OS, so sharing a heap page with another lock could
/// let that owner's unlock inadvertently make this key pageable.
struct LockedKey {
    // Fields drop in declaration order, after Drop wipes the key.
    _guard: region::LockGuard,
    storage: Box<[u8]>,
    offset: usize,
}

impl LockedKey {
    fn allocate() -> Option<Self> {
        let page = region::page::size();
        let storage = vec![0_u8; page * 2].into_boxed_slice();
        let offset = storage.as_ptr().align_offset(page);
        let guard = region::lock(storage[offset..].as_ptr(), page).ok()?;
        Some(Self {
            _guard: guard,
            storage,
            offset,
        })
    }

    fn fill(mut self, key: &[u8; 32]) -> Self {
        self.storage[self.offset..self.offset + 32].copy_from_slice(key);
        self
    }

    fn read(&self) -> Zeroizing<[u8; 32]> {
        let mut key = Zeroizing::new([0_u8; 32]);
        key.copy_from_slice(&self.storage[self.offset..self.offset + 32]);
        key
    }
}

impl Drop for LockedKey {
    fn drop(&mut self) {
        self.storage[..].zeroize();
    }
}

pub struct AtRest {
    vault: Box<dyn KeyVault>,
    /// Exists once a key has been created. See [`AtRest::key`].
    marker: PathBuf,
    store_dir: PathBuf,
    /// Wiped from memory when this goes away.
    key: Mutex<Option<LockedKey>>,
    /// One sealing or rewriting of a recording at a time, so the launch sweep
    /// and a recording that just ended cannot work on the same file at once.
    recording_lock: Mutex<()>,
    /// One writer to the store at a time, so two saves of the same entry
    /// cannot interleave their temp files.
    store_lock: Mutex<()>,
    /// Copies of PBX data (the company directory and its photos).
    cache_dir: PathBuf,
    cache_lock: Mutex<()>,
}

impl AtRest {
    pub fn new(vault: Box<dyn KeyVault>, data_dir: &Path) -> Self {
        Self {
            vault,
            marker: data_dir.join("at-rest.marker"),
            store_dir: data_dir.join("secure"),
            key: Mutex::new(None),
            recording_lock: Mutex::new(()),
            store_lock: Mutex::new(()),
            cache_dir: data_dir.join("cache"),
            cache_lock: Mutex::new(()),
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
    pub fn key(&self) -> Result<Zeroizing<[u8; 32]>, AtRestError> {
        self.key_with(LockedKey::allocate)
    }

    fn key_with(
        &self,
        allocate: impl FnOnce() -> Option<LockedKey>,
    ) -> Result<Zeroizing<[u8; 32]>, AtRestError> {
        let mut cached = self.key.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(key) = cached.as_ref() {
            return Ok(key.read());
        }
        let unavailable = |why: String| {
            AtRestError::new(
                Code::KeyUnavailable,
                format!("The system keychain is not available, so Aria cannot encrypt or open protected data right now: {why}"),
            )
        };
        let key = match self.vault.load().map_err(unavailable)?.map(Zeroizing::new) {
            Some(bytes) => {
                let key: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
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
                Zeroizing::new(key)
            }
            None if self.marker.exists() => return Err(AtRestError::new(
                Code::KeyLost,
                "The encryption key is missing from the system keychain, so protected recordings and history cannot be opened. Nothing has been deleted; if the key is restored they will open again.",
            )),
            None => self.create_key()?,
        };
        // If locking fails, return this one short-lived copy and consult the
        // vault again next time. Never retain an unlocked fallback.
        *cached = allocate().map(|slot| slot.fill(&key));
        Ok(key)
    }

    /// Make a new key, keep it in the keychain and note that one exists.
    fn create_key(&self) -> Result<Zeroizing<[u8; 32]>, AtRestError> {
        let mut key = Zeroizing::new([0_u8; 32]);
        fill_random(&mut *key);
        self.vault.store(&*key).map_err(|why| {
            AtRestError::new(
                Code::KeyUnavailable,
                format!("The system keychain is not available, so Aria cannot encrypt or open protected data right now: {why}"),
            )
        })?;
        self.write_marker()
            .map_err(|e| AtRestError::io("recording that a key exists", &e))?;
        Ok(key)
    }

    fn write_marker(&self) -> io::Result<()> {
        if let Some(dir) = self.marker.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.marker, b"1")
    }

    /// `None` when protection works; otherwise why it does not. That is the key
    /// being out of reach or lost, or a stored entry that is sealed under some
    /// other key (a definite failure, never a transient read error).
    pub fn problem(&self) -> Option<AtRestError> {
        let key = match self.key() {
            Ok(key) => key,
            Err(e) => return Some(e),
        };
        let _guard = self.store_lock.lock().unwrap_or_else(|p| p.into_inner());
        STORE_NAMES.iter().find_map(|name| {
            let path = self.store_dir.join(format!("{name}.enc"));
            match store_entry_state(&key, name, &path) {
                EntryState::Unreadable(e) => Some(e),
                _ => None,
            }
        })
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
        let _guard = self
            .recording_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // Checked under the lock: another sealing may have just finished.
        if is_encrypted_file(path).map_err(io_err)? {
            return Ok(Protected::Already);
        }
        let key = self.key()?;
        let context = recording_context(path);
        let tmp = tmp_path(path);
        let sealed = (|| {
            let mut src = BufReader::new(File::open(path).map_err(io_err)?);
            let out = create_private(&tmp).map_err(io_err)?;
            let mut writer = BufWriter::new(out);
            let plain_hash = encrypt_stream(&key, &context, &mut src, &mut writer)?;
            writer.flush().map_err(io_err)?;
            writer.get_ref().sync_all().map_err(io_err)?;
            Ok(plain_hash)
        })();
        commit_sealed(&key, &context, &context, &tmp, path, sealed).map(|()| Protected::Encrypted)
    }

    /// Rewrite a recording sealed in the first format as the current one,
    /// which binds it to its own file name. The same copy, check and rename as
    /// [`protect_recording`], with the old file decrypted straight into the new
    /// one: nothing goes to disk as plaintext.
    fn upgrade_recording(&self, key: &[u8; 32], path: &Path) -> Result<(), AtRestError> {
        let io_err = |e: io::Error| AtRestError::io("upgrading the recording", &e);
        let _guard = self
            .recording_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // Another reader may have done it while this one waited.
        if !is_v1_file(path).map_err(io_err)? {
            return Ok(());
        }
        let context = recording_context(path);
        let tmp = tmp_path(path);
        let sealed = (|| {
            let mut src = BufReader::new(File::open(path).map_err(io_err)?);
            let mut writer = BufWriter::new(create_private(&tmp).map_err(io_err)?);
            let mut sealer = Sealer::new(key, &context, CHUNK, &mut writer)?;
            decrypt_stream_legacy(key, b"", LEGACY_RECORDING_CONTEXT, &mut src, &mut sealer)?;
            let hash = sealer.finish()?;
            writer.flush().map_err(io_err)?;
            writer.get_ref().sync_all().map_err(io_err)?;
            Ok(hash)
        })();
        commit_sealed(key, &context, &context, &tmp, path, sealed)
    }

    /// The key for reading a sealed recording, after rewriting an old-format
    /// one. A rewrite that cannot be done (a read-only disk) is not a reason to
    /// refuse to play: the old format still opens.
    fn recording_key(&self, path: &Path) -> Result<Zeroizing<[u8; 32]>, AtRestError> {
        let key = self.key()?;
        if is_v1_file(path).unwrap_or(false) {
            if let Err(e) = self.upgrade_recording(&key, path) {
                log::warn!("could not upgrade {}: {e}", path.display());
            }
        }
        Ok(key)
    }

    /// A recording's audio, decrypted in memory. A file that is not encrypted
    /// (one from before this, or written while the keychain was unreachable)
    /// is returned as it is. The whole recording is held, so this is for work
    /// that needs it all (transcription); playback reads ranges instead, see
    /// [`AtRest::open_recording`].
    #[cfg(any(feature = "ai", test))]
    pub fn read_recording(&self, path: &Path) -> Result<Vec<u8>, AtRestError> {
        let io_err = |e: io::Error| AtRestError::io("reading the recording", &e);
        if !is_encrypted_file(path).map_err(io_err)? {
            return std::fs::read(path).map_err(io_err);
        }
        let key = self.recording_key(path)?;
        let mut out = Vec::new();
        let mut src = BufReader::new(File::open(path).map_err(io_err)?);
        decrypt_stream_legacy(
            &key,
            &recording_context(path),
            LEGACY_RECORDING_CONTEXT,
            &mut src,
            &mut out,
        )?;
        Ok(out)
    }

    /// A recording opened for reading any part of it. Decrypts only the
    /// chunks a read touches, so playing or seeking in an hour-long call
    /// holds a few hundred kilobytes, not the call.
    pub fn open_recording(&self, path: &Path) -> Result<RecordingReader, AtRestError> {
        let io_err = |e: io::Error| AtRestError::io("reading the recording", &e);
        if !is_encrypted_file(path).map_err(io_err)? {
            let file = File::open(path).map_err(io_err)?;
            let len = file.metadata().map_err(io_err)?.len();
            return Ok(RecordingReader::Plain { file, len });
        }
        let key = self.recording_key(path)?;
        let file = File::open(path).map_err(io_err)?;
        SealedReader::open(
            &key,
            file,
            &recording_context(path),
            LEGACY_RECORDING_CONTEXT,
        )
        .map(|r| RecordingReader::Sealed(Box::new(r)))
    }

    /// Write a decrypted copy of a recording to `dest`: the one way plaintext
    /// leaves the app on purpose, to a place the person chose. Readable by its
    /// owner only; they can loosen that if they mean to share it.
    pub fn export_recording(&self, path: &Path, dest: &Path) -> Result<(), AtRestError> {
        let io_err = |e: io::Error| AtRestError::io("exporting the recording", &e);
        let sealed = is_encrypted_file(path).map_err(io_err)?;
        let key = if sealed {
            Some(self.recording_key(path)?)
        } else {
            None
        };
        // Beside the destination, so a failed export does not leave half a
        // file under the name the person chose.
        let tmp = tmp_path(dest);
        let result = (|| {
            let mut src = BufReader::new(File::open(path).map_err(io_err)?);
            let mut out = BufWriter::new(create_private(&tmp).map_err(io_err)?);
            match &key {
                Some(key) => {
                    decrypt_stream_legacy(
                        key,
                        &recording_context(path),
                        LEGACY_RECORDING_CONTEXT,
                        &mut src,
                        &mut out,
                    )?;
                }
                None => {
                    io::copy(&mut src, &mut out).map_err(io_err)?;
                }
            }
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

        // An existing entry this key definitely cannot open is set aside, not
        // overwritten: it may open again if the right key comes back. A read
        // that merely failed (the disk, a permission) says nothing about the
        // bytes, so it is an error to retry, never a reason to move anything.
        match store_entry_state(&key, name, &path) {
            EntryState::Missing | EntryState::Readable => {}
            EntryState::Error(e) => return Err(e),
            EntryState::Unreadable(_) => {
                let aside = path.with_extension(format!("enc.unreadable-{}", unix_stamp()));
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

    /// Recover from data this device can no longer open, without deleting any
    /// of it.
    ///
    /// Whatever cannot be opened is moved aside (stored entries get an
    /// `.unreadable-<time>` suffix; sealed recordings go to an `unreadable-<time>`
    /// folder beside them), and if the key is what is missing, a new one is
    /// made and kept. Afterwards Aria starts with empty history and contacts
    /// and records into a store it can open. The moved files stay where the
    /// person can find them, in case the old key is restored.
    ///
    /// Refuses when the keychain is merely out of reach, since that is not
    /// loss and waiting fixes it.
    pub fn start_fresh(&self, recordings_dir: Option<&Path>) -> Result<FreshReport, AtRestError> {
        let io_err = |e: io::Error| AtRestError::io("moving unreadable data aside", &e);
        let _store = self.store_lock.lock().unwrap_or_else(|p| p.into_inner());
        let _recordings = self
            .recording_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // With a usable key only what that key cannot open is moved; with the
        // key gone, everything sealed is out of reach.
        let usable = match self.key() {
            Ok(key) => Some(key),
            Err(e) if e.code == Code::KeyLost => None,
            Err(e) => return Err(e),
        };
        let stamp = unix_stamp();
        let mut report = FreshReport::default();

        for name in STORE_NAMES {
            let path = self.store_dir.join(format!("{name}.enc"));
            let unreadable = match &usable {
                None => path.exists(),
                Some(key) => match store_entry_state(key, name, &path) {
                    EntryState::Unreadable(_) => true,
                    EntryState::Error(e) => return Err(e),
                    _ => false,
                },
            };
            if unreadable {
                let aside = path.with_extension(format!("enc.unreadable-{stamp}"));
                std::fs::rename(&path, &aside).map_err(io_err)?;
                report.store_entries += 1;
            }
        }

        if let Some(dir) = recordings_dir {
            let aside_dir = dir.join(format!("unreadable-{stamp}"));
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if !entry.metadata().is_ok_and(|m| m.is_file())
                    || !is_encrypted_file(&path).unwrap_or(false)
                {
                    continue;
                }
                let unreadable = match &usable {
                    None => true,
                    Some(key) => match File::open(&path) {
                        Ok(file) => matches!(
                            SealedReader::open(key, file, &recording_context(&path), LEGACY_RECORDING_CONTEXT)
                                .and_then(|mut r| r.read_range(0, 1)),
                            Err(e) if e.code == Code::Corrupt
                        ),
                        Err(_) => false,
                    },
                };
                if unreadable {
                    std::fs::create_dir_all(&aside_dir).map_err(io_err)?;
                    let name = entry.file_name();
                    std::fs::rename(&path, aside_dir.join(name)).map_err(io_err)?;
                    report.recordings += 1;
                }
            }
        }

        if usable.is_none() {
            let mut cached = self.key.lock().unwrap_or_else(|p| p.into_inner());
            let key = self.create_key()?;
            *cached = LockedKey::allocate().map(|slot| slot.fill(&key));
        }
        Ok(report)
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

    // ── The cache (copies of PBX data that can be fetched again) ──
    //
    // Kept apart from the store: only the backend names these entries, and an
    // entry that cannot be opened is not loss to report but a copy to fetch
    // again, so it is removed instead of set aside.

    fn cache_path(&self, name: &str) -> Result<PathBuf, AtRestError> {
        let ok = !name.is_empty()
            && name.len() <= 128
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if !ok {
            return Err(AtRestError::new(Code::Io, "not a cache entry name"));
        }
        Ok(self.cache_dir.join(format!("{name}.enc")))
    }

    fn cache_context(name: &str) -> Vec<u8> {
        format!("cache:{name}").into_bytes()
    }

    /// A cached copy, or `None` when there is none or it cannot be opened
    /// (which removes it). An error only when the key is out of reach.
    pub fn cache_get(&self, name: &str) -> Result<Option<Vec<u8>>, AtRestError> {
        let path = self.cache_path(name)?;
        let _guard = self.cache_lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut file = match File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(AtRestError::io("reading cached data", &e)),
        };
        let key = self.key()?;
        let mut out = Vec::new();
        match decrypt_stream(&key, &Self::cache_context(name), &mut file, &mut out) {
            Ok(_) => Ok(Some(out)),
            Err(e) if e.code == Code::Corrupt => {
                drop(file);
                let _ = std::fs::remove_file(&path);
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    pub fn cache_set(&self, name: &str, value: &[u8]) -> Result<(), AtRestError> {
        let path = self.cache_path(name)?;
        let io_err = |e: io::Error| AtRestError::io("caching data", &e);
        let _guard = self.cache_lock.lock().unwrap_or_else(|p| p.into_inner());
        let key = self.key()?;
        std::fs::create_dir_all(&self.cache_dir).map_err(io_err)?;
        let tmp = tmp_path(&path);
        let result = (|| {
            let mut out = BufWriter::new(create_private(&tmp).map_err(io_err)?);
            let mut input = value;
            encrypt_stream(&key, &Self::cache_context(name), &mut input, &mut out)?;
            out.flush().map_err(io_err)?;
            drop(out);
            replace(&tmp, &path).map_err(io_err)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    /// The names of the cached entries that start with `prefix`.
    pub fn cache_list(&self, prefix: &str) -> Vec<String> {
        let _guard = self.cache_lock.lock().unwrap_or_else(|p| p.into_inner());
        std::fs::read_dir(&self.cache_dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let stem = name.strip_suffix(".enc")?;
                stem.starts_with(prefix).then(|| stem.to_string())
            })
            .collect()
    }

    pub fn cache_remove(&self, name: &str) -> Result<(), AtRestError> {
        let path = self.cache_path(name)?;
        let _guard = self.cache_lock.lock().unwrap_or_else(|p| p.into_inner());
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(AtRestError::io("removing cached data", &e)),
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

    /// A fresh random key per test. Fixed keys read as hard-coded secrets to
    /// code scanning, and no test depends on a key's value.
    fn test_key() -> [u8; 32] {
        rand::random()
    }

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
        pub(crate) fn lose_key(&self) {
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

    /// Length of a sealed file's header (the identity is variable).
    fn hl(sealed: &[u8]) -> usize {
        FIXED + u16::from_be_bytes([sealed[HEADER_V1], sealed[HEADER_V1 + 1]]) as usize
    }

    /// A file as the first format wrote it: no identity in the header, the
    /// constant context only in the authenticated data.
    fn seal_v1(key: &[u8; 32], chunk: usize, data: &[u8]) -> Vec<u8> {
        let prefix = [3_u8; PREFIX];
        let mut out = MAGIC_V1.to_vec();
        out.extend_from_slice(&(chunk as u32).to_be_bytes());
        out.extend_from_slice(&prefix);
        let mut aad = out.clone();
        aad.extend_from_slice(LEGACY_RECORDING_CONTEXT);
        let c = cipher(key);
        let pieces: Vec<&[u8]> = if data.is_empty() {
            vec![&[][..]]
        } else {
            data.chunks(chunk).collect()
        };
        for (i, piece) in pieces.iter().enumerate() {
            let last = i + 1 == pieces.len();
            out.extend(
                c.encrypt(
                    &nonce(&prefix, i as u32, last),
                    Payload {
                        msg: piece,
                        aad: &aad,
                    },
                )
                .unwrap(),
            );
        }
        out
    }

    fn audio(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    fn open(key: &[u8; 32], ctx: &[u8], sealed: &[u8]) -> Result<Vec<u8>, AtRestError> {
        let mut out = Vec::new();
        decrypt_stream(key, ctx, &mut &sealed[..], &mut out).map(|_| out)
    }

    // ── format ──

    #[test]
    fn data_round_trips_whatever_its_length_against_the_chunk_size() {
        let key = test_key();
        for len in [0, 1, 15, 16, 17, 31, 32, 33, 100] {
            let data: Vec<u8> = (0..len as u8).collect();
            let sealed = seal(&key, b"c", 16, &data);
            assert_eq!(open(&key, b"c", &sealed).unwrap(), data, "len {len}");
        }
    }

    #[test]
    fn sealed_data_does_not_contain_the_plaintext() {
        let key = test_key();
        let data = b"caller +15551234567 said something private".to_vec();
        let sealed = seal(&key, b"c", CHUNK, &data);
        assert!(!sealed.windows(10).any(|w| w == &data[..10]));
        assert!(sealed.starts_with(MAGIC));
    }

    #[test]
    fn every_file_gets_its_own_nonce_prefix() {
        let key = test_key();
        let a = seal(&key, b"c", CHUNK, b"same");
        let b = seal(&key, b"c", CHUNK, b"same");
        assert_ne!(a, b);
    }

    #[test]
    fn a_different_key_does_not_open_it() {
        let sealed = seal(&test_key(), b"c", 16, b"secret");
        let err = open(&test_key(), b"c", &sealed).unwrap_err();
        assert_eq!(err.code, Code::Corrupt);
    }

    #[test]
    fn a_different_context_does_not_open_it() {
        let key = test_key();
        let sealed = seal(&key, b"store:contacts", 16, b"secret");
        assert!(open(&key, b"store:call_history", &sealed).is_err());
    }

    #[test]
    fn a_flipped_byte_is_detected() {
        let key = test_key();
        let mut sealed = seal(&key, b"c", 16, &[9_u8; 50]);
        let mid = hl(&sealed) + 20;
        sealed[mid] ^= 1;
        assert_eq!(open(&key, b"c", &sealed).unwrap_err().code, Code::Corrupt);
    }

    #[test]
    fn a_file_cut_at_a_chunk_boundary_is_an_error_not_a_shorter_file() {
        let key = test_key();
        let sealed = seal(&key, b"c", 16, &[9_u8; 64]);
        // Keep the header and the first two whole sealed chunks.
        let cut = &sealed[..hl(&sealed) + 2 * (16 + TAG)];
        assert_eq!(open(&key, b"c", cut).unwrap_err().code, Code::Corrupt);
    }

    #[test]
    fn swapped_chunks_are_detected() {
        let key = test_key();
        let mut sealed = seal(&key, b"c", 16, &[9_u8; 64]);
        let c = 16 + TAG;
        let (a, b) = (hl(&sealed), hl(&sealed) + c);
        let first = sealed[a..a + c].to_vec();
        let second = sealed[b..b + c].to_vec();
        sealed[a..a + c].copy_from_slice(&second);
        sealed[b..b + c].copy_from_slice(&first);
        assert!(open(&key, b"c", &sealed).is_err());
    }

    #[test]
    fn a_plain_file_is_not_mistaken_for_a_sealed_one() {
        assert_eq!(
            open(&test_key(), b"c", &wav(100)).unwrap_err().code,
            Code::Corrupt
        );
    }

    #[test]
    fn a_header_claiming_a_huge_chunk_is_refused() {
        let key = test_key();
        let mut sealed = seal(&key, b"c", 16, b"x");
        sealed[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(open(&key, b"c", &sealed).unwrap_err().code, Code::Corrupt);
    }

    // ── key handling ──

    #[test]
    fn lock_refusal_skips_cache_for_created_and_loaded_keys() {
        let (_dir, vault, at_rest) = setup();
        let original = at_rest.key_with(|| None).unwrap();
        assert!(at_rest.key.lock().unwrap().is_none());
        assert_eq!(original, at_rest.key_with(|| None).unwrap());
        assert!(at_rest.key.lock().unwrap().is_none());
        vault.set_down(true);
        assert_eq!(at_rest.key().unwrap_err().code, Code::KeyUnavailable);
        vault.set_down(false);
        assert_eq!(original, at_rest.key().unwrap());
    }

    #[test]
    fn a_locked_cache_owns_its_page_and_survives_a_vault_outage() {
        let (_dir, vault, at_rest) = setup();
        let original = at_rest.key().unwrap();
        {
            let cached = at_rest.key.lock().unwrap();
            let Some(slot) = cached.as_ref() else {
                // Sandboxed hosts can disallow page locking entirely.
                return;
            };
            let page = region::page::size();
            assert!(slot.storage[slot.offset..]
                .as_ptr()
                .addr()
                .is_multiple_of(page));
            assert!(slot.storage.len() - slot.offset >= page);
        }
        vault.set_down(true);
        assert_eq!(original, at_rest.key().unwrap());
    }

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
        let leftover = rec.join("a.wav.0123456789ab.enc-tmp");
        write_old(&leftover, b"ARIAENC2 half a copy");

        let report = at_rest
            .migrate_recordings(&rec, Duration::from_secs(60))
            .unwrap();

        assert_eq!(report.encrypted, 1);
        assert!(!leftover.exists());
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
    fn a_cached_copy_round_trips_sealed_and_a_damaged_one_is_dropped() {
        let (dir, _v, at_rest) = setup();
        at_rest
            .cache_set("directory-abc", b"{\"people\":[\"Alice\"]}")
            .unwrap();
        assert_eq!(
            at_rest.cache_get("directory-abc").unwrap().as_deref(),
            Some(&b"{\"people\":[\"Alice\"]}"[..])
        );
        let path = dir.path().join("cache/directory-abc.enc");
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.windows(5).any(|w| w == b"Alice"));
        // A copy sealed for another name does not open under this one.
        std::fs::copy(&path, dir.path().join("cache/photo-x.enc")).unwrap();
        assert_eq!(at_rest.cache_get("photo-x").unwrap(), None);
        assert!(!dir.path().join("cache/photo-x.enc").exists());
        at_rest.cache_remove("directory-abc").unwrap();
        assert_eq!(at_rest.cache_get("directory-abc").unwrap(), None);
        for bad in ["", "../secure/contacts", "A", "a/b", "a.b"] {
            assert!(at_rest.cache_set(bad, b"x").is_err(), "{bad}");
        }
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
        *vault.key.lock().unwrap() = Some(test_key().to_vec());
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

    // ── ranges ──

    #[test]
    fn ranges_decrypt_correctly_across_chunk_boundaries() {
        let (dir, _v, at_rest) = setup();
        let path = dir.path().join("call.wav");
        let data = audio(3 * CHUNK + 1234);
        std::fs::write(&path, &data).unwrap();
        at_rest.protect_recording(&path).unwrap();

        let mut reader = at_rest.open_recording(&path).unwrap();
        assert_eq!(reader.len(), data.len() as u64);
        let c = CHUNK as u64;
        for (start, len) in [
            (0, 1),
            (c - 5, 10),
            (c - 1, 2),
            (c, CHUNK),
            (2 * c - 1, CHUNK + 2),
            (3 * c, 5000),
            (data.len() as u64 - 3, 100),
            (0, data.len()),
        ] {
            let end = (start as usize + len).min(data.len());
            assert_eq!(
                reader.read_range(start, len).unwrap(),
                data[start as usize..end],
                "start {start} len {len}"
            );
        }
        assert!(reader.read_range(data.len() as u64, 10).unwrap().is_empty());
    }

    #[test]
    fn lengths_are_exact_whatever_the_chunk_alignment() {
        let (dir, _v, at_rest) = setup();
        for len in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK] {
            let path = dir.path().join(format!("{len}.wav"));
            std::fs::write(&path, audio(len)).unwrap();
            at_rest.protect_recording(&path).unwrap();
            let mut reader = at_rest.open_recording(&path).unwrap();
            assert_eq!(reader.len(), len as u64, "len {len}");
            assert_eq!(reader.read_range(0, len).unwrap(), audio(len), "len {len}");
        }
    }

    #[test]
    fn a_range_decrypts_only_the_chunks_it_touches() {
        // Memory stays bounded because untouched chunks are never opened:
        // damage to a later chunk does not affect a read of an earlier one,
        // and is caught as soon as a read reaches it.
        let (dir, _v, at_rest) = setup();
        let path = dir.path().join("call.wav");
        std::fs::write(&path, audio(4 * CHUNK)).unwrap();
        at_rest.protect_recording(&path).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let third = hl(&bytes) + 2 * (CHUNK + TAG) + 100;
        bytes[third] ^= 1;
        std::fs::write(&path, bytes).unwrap();

        let mut reader = at_rest.open_recording(&path).unwrap();
        assert_eq!(
            reader.read_range(10, 100).unwrap(),
            audio(4 * CHUNK)[10..110]
        );
        assert_eq!(
            reader
                .read_range(2 * CHUNK as u64 + 50, 10)
                .unwrap_err()
                .code,
            Code::Corrupt
        );
    }

    #[test]
    fn a_plain_recording_reads_by_range_too() {
        let (dir, _v, at_rest) = setup();
        let path = dir.path().join("plain.wav");
        std::fs::write(&path, wav(500)).unwrap();
        let mut reader = at_rest.open_recording(&path).unwrap();
        assert_eq!(reader.len(), wav(500).len() as u64);
        assert_eq!(reader.read_range(4, 8).unwrap(), wav(500)[4..12]);
    }

    // ── identity binding ──

    #[test]
    fn a_sealed_recording_cannot_be_swapped_over_another() {
        let (dir, _v, at_rest) = setup();
        let (a, b) = (dir.path().join("a.wav"), dir.path().join("b.wav"));
        std::fs::write(&a, wav(300)).unwrap();
        std::fs::write(&b, wav(400)).unwrap();
        at_rest.protect_recording(&a).unwrap();
        at_rest.protect_recording(&b).unwrap();

        std::fs::copy(&a, &b).unwrap();

        assert_eq!(at_rest.read_recording(&b).unwrap_err().code, Code::Corrupt);
        assert_eq!(
            at_rest.open_recording(&b).err().unwrap().code,
            Code::Corrupt
        );
        assert_eq!(
            at_rest
                .export_recording(&b, &dir.path().join("out.wav"))
                .unwrap_err()
                .code,
            Code::Corrupt
        );
        assert_eq!(at_rest.read_recording(&a).unwrap(), wav(300));
    }

    #[test]
    fn the_identity_in_the_header_cannot_be_edited_to_match() {
        let (dir, _v, at_rest) = setup();
        let (a, b) = (dir.path().join("a.wav"), dir.path().join("b.wav"));
        std::fs::write(&a, wav(300)).unwrap();
        at_rest.protect_recording(&a).unwrap();
        // Same-length name, so only the identity bytes change.
        let mut bytes = std::fs::read(&a).unwrap();
        let at = bytes.windows(5).position(|w| w == b"a.wav").unwrap();
        bytes[at..at + 5].copy_from_slice(b"b.wav");
        std::fs::write(&b, bytes).unwrap();
        assert_eq!(at_rest.read_recording(&b).unwrap_err().code, Code::Corrupt);
    }

    #[test]
    fn a_recording_sealed_the_old_way_still_opens_and_is_rewritten_on_first_read() {
        let (dir, _v, at_rest) = setup();
        let key = at_rest.key().unwrap();
        let data = audio(2 * CHUNK + 77);
        let path = dir.path().join("old.wav");
        std::fs::write(&path, seal_v1(&key, CHUNK, &data)).unwrap();
        assert!(is_v1_file(&path).unwrap());

        assert_eq!(at_rest.read_recording(&path).unwrap(), data);

        assert!(!is_v1_file(&path).unwrap());
        assert!(std::fs::read(&path).unwrap().starts_with(MAGIC));
        assert_eq!(at_rest.read_recording(&path).unwrap(), data);
        // And now it is bound to its name like any other.
        let other = dir.path().join("other.wav");
        std::fs::copy(&path, &other).unwrap();
        assert_eq!(
            at_rest.read_recording(&other).unwrap_err().code,
            Code::Corrupt
        );
    }

    #[test]
    fn opening_an_old_recording_for_playback_rewrites_it_too() {
        let (dir, _v, at_rest) = setup();
        let key = at_rest.key().unwrap();
        let data = audio(CHUNK + 5);
        let path = dir.path().join("old.wav");
        std::fs::write(&path, seal_v1(&key, CHUNK, &data)).unwrap();
        let mut reader = at_rest.open_recording(&path).unwrap();
        assert_eq!(
            reader.read_range(CHUNK as u64 - 2, 4).unwrap(),
            data[CHUNK - 2..CHUNK + 2]
        );
        assert!(!is_v1_file(&path).unwrap());
    }

    // ── transient errors, races ──

    #[test]
    fn a_read_error_on_a_stored_entry_is_not_taken_for_an_unreadable_one() {
        let (dir, _v, at_rest) = setup();
        at_rest.store_set("contacts", "[1]").unwrap();
        // The entry's path now cannot be read as a file: an I/O failure, not
        // a failed authentication.
        let path = dir.path().join("secure/contacts.enc");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();

        let err = at_rest.store_set("contacts", "[2]").unwrap_err();

        assert_eq!(err.code, Code::Io);
        assert!(path.is_dir(), "left where it was");
        let aside = std::fs::read_dir(dir.path().join("secure"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("unreadable"))
            .count();
        assert_eq!(aside, 0, "nothing was moved aside");
    }

    #[test]
    fn temp_names_are_unique_per_call() {
        let p = Path::new("/x/a.wav");
        let (a, b) = (tmp_path(p), tmp_path(p));
        assert_ne!(a, b);
        assert!(a.to_string_lossy().ends_with(TMP_SUFFIX));
        assert_eq!(a.parent(), p.parent());
    }

    #[test]
    fn a_copy_whose_hash_does_not_match_is_discarded_and_the_original_kept() {
        let (dir, _v, at_rest) = setup();
        let key = at_rest.key().unwrap();
        let path = dir.path().join("a.wav");
        std::fs::write(&path, wav(200)).unwrap();
        let context = recording_context(&path);
        let tmp = tmp_path(&path);
        // A well-formed sealed copy of something other than `a.wav`'s audio.
        let hash = std::fs::File::create(&tmp)
            .map_err(|e| AtRestError::io("t", &e))
            .and_then(|mut out| {
                encrypt_stream(&key, &context, &mut &b"different audio"[..], &mut out)
            })
            .unwrap();
        // The hash of the original audio, which the copy does not match.
        let original: [u8; 32] = Sha256::digest(wav(200)).into();
        assert_ne!(hash, original);

        let err = commit_sealed(&key, &context, &context, &tmp, &path, Ok(original)).unwrap_err();

        assert_eq!(err.code, Code::Corrupt);
        assert!(!tmp.exists());
        assert_eq!(std::fs::read(&path).unwrap(), wav(200));
    }

    #[test]
    fn a_sweep_and_a_save_of_the_same_file_do_not_collide() {
        let (dir, _v, at_rest) = setup();
        let at_rest = std::sync::Arc::new(at_rest);
        let rec = dir.path().join("rec");
        std::fs::create_dir(&rec).unwrap();
        let data = audio(5 * CHUNK + 9);
        write_old(&rec.join("a.wav"), &data);
        let threads: Vec<_> = (0..6)
            .map(|i| {
                let at_rest = at_rest.clone();
                let rec = rec.clone();
                std::thread::spawn(move || {
                    if i % 2 == 0 {
                        at_rest.protect_recording(&rec.join("a.wav")).unwrap();
                    } else {
                        at_rest
                            .migrate_recordings(&rec, Duration::from_secs(60))
                            .unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(at_rest.read_recording(&rec.join("a.wav")).unwrap(), data);
        let leftovers = std::fs::read_dir(&rec)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(TMP_SUFFIX))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn an_export_is_owner_only() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let (dir, _v, at_rest) = setup();
            let path = dir.path().join("a.wav");
            std::fs::write(&path, wav(200)).unwrap();
            at_rest.protect_recording(&path).unwrap();
            let out = dir.path().join("out.wav");
            at_rest.export_recording(&path, &out).unwrap();
            assert_eq!(
                std::fs::metadata(&out).unwrap().permissions().mode() & 0o077,
                0
            );
            // An unsealed recording, copied out the same way.
            let plain = dir.path().join("plain.wav");
            std::fs::write(&plain, wav(50)).unwrap();
            let out2 = dir.path().join("out2.wav");
            at_rest.export_recording(&plain, &out2).unwrap();
            assert_eq!(
                std::fs::metadata(&out2).unwrap().permissions().mode() & 0o077,
                0
            );
            assert_eq!(std::fs::read(&out2).unwrap(), wav(50));
        }
    }

    // ── locked keychain and recovery ──

    #[test]
    fn a_locked_keychain_is_retried_on_the_next_access() {
        let (dir, vault, at_rest) = setup();
        at_rest.store_set("contacts", "[1]").unwrap();
        vault.set_down(true);
        let at_rest = relaunch(&dir, &vault);
        assert_eq!(
            at_rest.store_get("contacts").unwrap_err().code,
            Code::KeyUnavailable
        );
        assert_eq!(
            at_rest.store_set("contacts", "[2]").unwrap_err().code,
            Code::KeyUnavailable
        );
        assert!(at_rest.problem().is_some());

        vault.set_down(false);

        // Same instance: the failure was not remembered.
        assert_eq!(
            at_rest.store_get("contacts").unwrap().as_deref(),
            Some("[1]")
        );
        at_rest.store_set("contacts", "[2]").unwrap();
        assert!(at_rest.problem().is_none());
    }

    #[test]
    fn start_fresh_is_refused_while_the_keychain_is_only_locked() {
        let (dir, vault, at_rest) = setup();
        at_rest.store_set("contacts", "[1]").unwrap();
        vault.set_down(true);
        let at_rest = relaunch(&dir, &vault);
        assert_eq!(
            at_rest.start_fresh(None).unwrap_err().code,
            Code::KeyUnavailable
        );
        assert!(dir.path().join("secure/contacts.enc").exists());
    }

    #[test]
    fn start_fresh_after_key_loss_moves_everything_aside_and_continues() {
        let (dir, vault, at_rest) = setup();
        let rec = dir.path().join("rec");
        std::fs::create_dir(&rec).unwrap();
        std::fs::write(rec.join("a.wav"), wav(300)).unwrap();
        at_rest.protect_recording(&rec.join("a.wav")).unwrap();
        std::fs::write(rec.join("b.wav"), wav(50)).unwrap(); // not sealed: stays
        at_rest.store_set("contacts", "[1]").unwrap();
        let sealed_recording = std::fs::read(rec.join("a.wav")).unwrap();
        let sealed_store = std::fs::read(dir.path().join("secure/contacts.enc")).unwrap();
        vault.lose_key();
        let at_rest = relaunch(&dir, &vault);
        assert_eq!(at_rest.problem().unwrap().code, Code::KeyLost);

        let report = at_rest.start_fresh(Some(&rec)).unwrap();

        assert_eq!(
            report,
            FreshReport {
                store_entries: 1,
                recordings: 1
            }
        );
        assert!(at_rest.problem().is_none());
        assert!(vault.has_key());
        // Moved, byte for byte, not deleted.
        let aside_store: Vec<_> = std::fs::read_dir(dir.path().join("secure"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("unreadable"))
            .collect();
        assert_eq!(aside_store.len(), 1);
        assert_eq!(std::fs::read(aside_store[0].path()).unwrap(), sealed_store);
        let aside_dir: Vec<_> = std::fs::read_dir(&rec)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_dir())
            .collect();
        assert_eq!(aside_dir.len(), 1);
        assert_eq!(
            std::fs::read(aside_dir[0].path().join("a.wav")).unwrap(),
            sealed_recording
        );
        assert!(rec.join("b.wav").exists());
        // And it carries on: new data is written and read back under the new key.
        assert_eq!(at_rest.store_get("contacts").unwrap(), None);
        at_rest.store_set("contacts", "[2]").unwrap();
        assert_eq!(
            at_rest.store_get("contacts").unwrap().as_deref(),
            Some("[2]")
        );
        // A later launch sees a healthy store, not a lost key.
        assert!(relaunch(&dir, &vault).problem().is_none());
    }

    #[test]
    fn start_fresh_with_a_working_key_moves_only_what_that_key_cannot_open() {
        let (dir, vault, at_rest) = setup();
        let rec = dir.path().join("rec");
        std::fs::create_dir(&rec).unwrap();
        std::fs::write(rec.join("a.wav"), wav(300)).unwrap();
        at_rest.protect_recording(&rec.join("a.wav")).unwrap();
        at_rest.store_set("contacts", "[1]").unwrap();
        // A different key from here on: the keychain item was recreated.
        *vault.key.lock().unwrap() = Some(test_key().to_vec());
        let at_rest = relaunch(&dir, &vault);
        at_rest.store_set("call_history", "[9]").unwrap(); // sealed under the new key
        assert_eq!(at_rest.problem().unwrap().code, Code::Corrupt);

        let report = at_rest.start_fresh(Some(&rec)).unwrap();

        assert_eq!(
            report,
            FreshReport {
                store_entries: 1,
                recordings: 1
            }
        );
        assert_eq!(
            at_rest.store_get("call_history").unwrap().as_deref(),
            Some("[9]")
        );
        assert!(at_rest.problem().is_none());
    }
}
