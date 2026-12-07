//! The room's live blob store (craft_office lane K3, as PdfCraft's lane P1 uses it): media bytes
//! over [`INLINE_MAX`] go to `PUT {base}/{room}` before the step that names them is asked for, and
//! every peer and the worker fetch them back with `GET {base}/{room}/{sha256}`. The step's
//! `media/<id>` value then carries `{sha256, len}` instead of the bytes (design 2.8, review I6).
//!
//! The client is the host's ([`BlobClient`]): it starts a request and answers through
//! [`BlobClient::poll`], so the browser (async fetch) and the desktop (a thread per request) share
//! one interface and the pump never blocks. [`MemBlobs`] stands in for the store in tests.
//!
//! Bytes are content-addressed: the bytes this process holds are in one table by their SHA-256
//! ([`keep`], [`known`]), so a rebuild reads them from there and never decodes a value again.
//! Each entry is held by the rooms that kept it ([`RoomBlobs`], one per live session); when the
//! last of them closes, the bytes go (review N1: the worker serves many rooms over its life).
//! Every byte read back is checked against its name. The client code follows PdfCraft's
//! `pdfcraft-live::blob` (lane P1); it belongs in a shared crate once a third app needs it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use sha2::{Digest, Sha256};

/// The largest media item written inline in a step (design 2.8); a larger one goes through the
/// blob store when the host gave one.
pub const INLINE_MAX: usize = 256 * 1024;

/// The store's own cap on one blob: craft_office's `live_blob_max_mb` default (32 MiB, lane K3).
/// A larger item cannot go through it and is refused as too large.
pub const BLOB_MAX: usize = 32 << 20;

/// Lowercase hex SHA-256 of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    crate::schema::hex(&Sha256::digest(bytes))
}

/// Whether `s` names a blob (64 lowercase hex digits).
#[must_use]
pub fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Bytes and the rooms that hold them.
struct Entry {
    bytes: Arc<Vec<u8>>,
    rooms: std::collections::BTreeSet<u64>,
}

static STORE: LazyLock<Mutex<HashMap<String, Entry>>> = LazyLock::new(Mutex::default);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static ROOMS: AtomicU64 = AtomicU64::new(1);

/// One live session's hold on the bytes it kept: dropped with the session, which lets go of them.
#[derive(Debug)]
pub struct RoomBlobs(u64);

impl RoomBlobs {
    #[must_use]
    pub fn new() -> RoomBlobs {
        RoomBlobs(ROOMS.fetch_add(1, Ordering::Relaxed))
    }
}

impl Default for RoomBlobs {
    fn default() -> Self {
        RoomBlobs::new()
    }
}

impl Drop for RoomBlobs {
    fn drop(&mut self) {
        let mut s = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        s.retain(|_, e| {
            e.rooms.remove(&self.0);
            !e.rooms.is_empty()
        });
    }
}

/// Keep `bytes` under their SHA-256 (returned) for `room`.
pub fn keep(bytes: Arc<Vec<u8>>, room: &RoomBlobs) -> String {
    let sha = sha256_hex(&bytes);
    let mut s = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let e = s.entry(sha.clone()).or_insert_with(|| {
        GENERATION.fetch_add(1, Ordering::Relaxed);
        Entry { bytes, rooms: std::collections::BTreeSet::new() }
    });
    e.rooms.insert(room.0);
    sha
}

/// Keep `bytes` fetched as `sha256` for `room`, when they are those bytes. False (and nothing
/// kept) else.
pub fn keep_checked(sha256: &str, bytes: Vec<u8>, room: &RoomBlobs) -> bool {
    if sha256_hex(&bytes) != sha256 {
        log::warn!("deckcraft-live: the blob store gave other bytes for {sha256}");
        return false;
    }
    keep(Arc::new(bytes), room);
    true
}

/// `room` holds the bytes named `sha256` too, when this process has them.
pub fn hold(sha256: &str, room: &RoomBlobs) {
    if let Some(e) = STORE.lock().unwrap_or_else(PoisonError::into_inner).get_mut(sha256) {
        e.rooms.insert(room.0);
    }
}

/// The bytes named `sha256`, when a room of this process holds them.
#[must_use]
pub fn known(sha256: &str) -> Option<Arc<Vec<u8>>> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner).get(sha256).map(|e| Arc::clone(&e.bytes))
}

/// How many blobs this process holds (tests, and a worker's health line).
#[must_use]
pub fn held() -> usize {
    STORE.lock().unwrap_or_else(PoisonError::into_inner).len()
}

/// Drop the bytes named `sha256` from this process (tests: as if another window had them).
#[cfg(any(test, feature = "test-util"))]
pub fn forget(sha256: &str) {
    STORE.lock().unwrap_or_else(PoisonError::into_inner).remove(sha256);
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Goes up whenever new bytes are kept (a cached rebuild that lacked them is stale).
#[must_use]
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// `Send` where the host needs it (native); nothing in a browser, whose fetch is not `Send`.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send> MaybeSend for T {}
/// `Send` where the host needs it (native); nothing in a browser, whose fetch is not `Send`.
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T> MaybeSend for T {}

/// Why a blob request failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlobError {
    /// The store has no such blob (404).
    NotFound,
    /// The room's grant ended or changed (409 `not_live`).
    NotLive,
    /// Refused for good: too large, the grant is full, read-only, wrong room (413, 403).
    Refused(String),
    /// Worth another try: the network, a rate limit, a server error.
    Failed(String),
}

impl std::fmt::Display for BlobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BlobError::NotFound => f.write_str("the blob is not in the store"),
            BlobError::NotLive => f.write_str("the live session's store is gone"),
            BlobError::Refused(why) => write!(f, "the store refused it: {why}"),
            BlobError::Failed(why) => write!(f, "the store did not answer: {why}"),
        }
    }
}

/// A finished request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlobDone {
    /// The upload of the blob named `sha256`.
    Put { sha256: String, result: Result<(), BlobError> },
    /// The download of `sha256`: the bytes as the store sent them (checked by the caller).
    Got { sha256: String, result: Result<Vec<u8>, BlobError> },
}

/// The host's blob store client: started now, answered by [`poll`](Self::poll).
pub trait BlobClient: MaybeSend {
    /// Start uploading `bytes`, named `sha256`.
    fn put(&mut self, sha256: &str, bytes: Arc<Vec<u8>>);
    /// Start downloading `sha256`.
    fn get(&mut self, sha256: &str);
    /// The requests finished since the last call.
    fn poll(&mut self) -> Vec<BlobDone>;
    /// A fresh ticket for the same room.
    fn set_ticket(&mut self, _ticket: &str) {}
}

/// The store's answer to a PUT: `{"sha256": ..., "size": ...}`.
///
/// # Errors
/// The store named other bytes, or answered something unreadable.
pub fn check_put(sha256: &str, size: usize, body: &[u8]) -> Result<(), BlobError> {
    let v: serde_json::Value = serde_json::from_slice(body).map_err(|e| BlobError::Failed(format!("an unreadable answer: {e}")))?;
    let got = v.get("sha256").and_then(serde_json::Value::as_str).unwrap_or_default();
    let n = v.get("size").and_then(serde_json::Value::as_u64).unwrap_or(u64::MAX);
    if got != sha256 || usize::try_from(n).ok() != Some(size) {
        return Err(BlobError::Refused("the store named the blob differently".into()));
    }
    Ok(())
}

/// A status and the `error` code of K3's JSON error body, as a [`BlobError`].
#[must_use]
pub fn status_error(status: u16, body: &[u8]) -> BlobError {
    let code = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(serde_json::Value::as_str).map(str::to_owned))
        .unwrap_or_default();
    match status {
        404 => BlobError::NotFound,
        409 => BlobError::NotLive,
        300..=399 => BlobError::Refused(format!("redirect (status {status})")),
        401 | 403 | 413 => BlobError::Refused(if code.is_empty() { format!("status {status}") } else { code }),
        _ => BlobError::Failed(if code.is_empty() { format!("status {status}") } else { code }),
    }
}

/// The routes of one room: `{base}/{room}` and `{base}/{room}/{sha256}`.
#[derive(Clone)]
pub struct BlobRoutes {
    base: String,
    room: String,
    ticket: String,
}

impl std::fmt::Debug for BlobRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the ticket.
        f.debug_struct("BlobRoutes").field("base", &self.base).field("room", &self.room).finish_non_exhaustive()
    }
}

impl BlobRoutes {
    /// `base` is the app's blob route without a trailing slash, for example
    /// `https://cloud.example/index.php/apps/craft_office/live/blob`; `room` the ticket's room.
    #[must_use]
    pub fn new(base: &str, room: &str, ticket: &str) -> BlobRoutes {
        BlobRoutes { base: base.trim_end_matches('/').to_owned(), room: path_segment(room), ticket: ticket.to_owned() }
    }

    #[must_use]
    pub fn put_url(&self) -> String {
        format!("{}/{}", self.base, self.room)
    }

    #[must_use]
    pub fn get_url(&self, sha256: &str) -> String {
        format!("{}/{}/{}", self.base, self.room, sha256)
    }

    #[must_use]
    pub fn auth(&self) -> String {
        format!("Craft {}", self.ticket)
    }

    /// The same routes with a fresh ticket.
    #[must_use]
    pub fn renewed(&self, ticket: &str) -> BlobRoutes {
        BlobRoutes { ticket: ticket.to_owned(), ..self.clone() }
    }
}

/// `s` as one URL path segment: unreserved characters and `:` as they are, the rest escaped.
#[must_use]
pub fn path_segment(s: &str) -> String {
    use std::fmt::Write as _;
    s.bytes().fold(String::with_capacity(s.len()), |mut out, b| {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b':') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

// ── in memory (tests) ─────────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct MemStore {
    blobs: HashMap<String, Vec<u8>>,
    fail_puts: usize,
    puts: usize,
    gets: usize,
}

/// An in-memory blob store shared by every client made from it (a test's craft_office).
#[derive(Clone, Default)]
pub struct MemBlobs(Arc<Mutex<MemStore>>);

impl MemBlobs {
    #[must_use]
    pub fn new() -> MemBlobs {
        MemBlobs::default()
    }

    fn with<R>(&self, f: impl FnOnce(&mut MemStore) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// A client of this store, for one peer.
    #[must_use]
    pub fn client(&self) -> MemBlobClient {
        MemBlobClient { store: self.clone(), waiting: Vec::new() }
    }

    /// Fail the next `n` uploads.
    pub fn fail_puts(&self, n: usize) {
        self.with(|s| s.fail_puts = n);
    }

    /// (uploads, downloads) answered so far.
    #[must_use]
    pub fn counts(&self) -> (usize, usize) {
        self.with(|s| (s.puts, s.gets))
    }

    #[must_use]
    pub fn contains(&self, sha256: &str) -> bool {
        self.with(|s| s.blobs.contains_key(sha256))
    }
}

/// One peer's client of a [`MemBlobs`]: answered at the next poll.
pub struct MemBlobClient {
    store: MemBlobs,
    waiting: Vec<(String, Option<Arc<Vec<u8>>>)>,
}

impl BlobClient for MemBlobClient {
    fn put(&mut self, sha256: &str, bytes: Arc<Vec<u8>>) {
        self.waiting.push((sha256.to_owned(), Some(bytes)));
    }

    fn get(&mut self, sha256: &str) {
        self.waiting.push((sha256.to_owned(), None));
    }

    fn poll(&mut self) -> Vec<BlobDone> {
        let waiting = std::mem::take(&mut self.waiting);
        self.store.with(|s| {
            waiting
                .into_iter()
                .map(|(sha256, bytes)| match bytes {
                    Some(b) => {
                        s.puts += 1;
                        let result = if s.fail_puts > 0 {
                            s.fail_puts -= 1;
                            Err(BlobError::Failed("the test store failed the upload".into()))
                        } else if sha256_hex(&b) != sha256 {
                            Err(BlobError::Refused("the store named the blob differently".into()))
                        } else if b.len() > BLOB_MAX {
                            Err(BlobError::Refused("too_large".into()))
                        } else {
                            s.blobs.insert(sha256.clone(), b.to_vec());
                            Ok(())
                        };
                        BlobDone::Put { sha256, result }
                    }
                    None => {
                        s.gets += 1;
                        let result = s.blobs.get(&sha256).cloned().ok_or(BlobError::NotFound);
                        BlobDone::Got { sha256, result }
                    }
                })
                .collect()
        })
    }
}

// ── desktop: K3's routes over native HTTP ─────────────────────────────────────────────────────

#[cfg(all(not(target_arch = "wasm32"), feature = "blob-http"))]
pub use native::HttpBlobs;

#[cfg(all(not(target_arch = "wasm32"), feature = "blob-http"))]
mod native {
    use std::io::Read;
    use std::sync::{Arc, Mutex, PoisonError};

    use super::{BLOB_MAX, BlobClient, BlobDone, BlobError, BlobRoutes, check_put, status_error};

    /// K3's routes over native HTTP, one thread per request.
    pub struct HttpBlobs {
        routes: Arc<Mutex<BlobRoutes>>,
        agent: ureq::Agent,
        done: Arc<Mutex<Vec<BlobDone>>>,
    }

    impl HttpBlobs {
        #[must_use]
        pub fn new(routes: BlobRoutes) -> HttpBlobs {
            // The routes never redirect and every request carries the ticket: a redirect is an
            // answer (refused), never followed to another host.
            let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
            let config = ureq::Agent::config_builder()
                .tls_config(tls)
                .http_status_as_error(false)
                .max_redirects(0)
                .max_redirects_will_error(false)
                .timeout_global(Some(std::time::Duration::from_secs(300)))
                .build();
            HttpBlobs { routes: Arc::new(Mutex::new(routes)), agent: config.into(), done: Arc::default() }
        }

        fn spawn(&self, job: impl FnOnce(&ureq::Agent, &BlobRoutes) -> BlobDone + Send + 'static) {
            let (agent, routes, done) = (self.agent.clone(), self.routes.clone(), self.done.clone());
            std::thread::spawn(move || {
                let routes = routes.lock().unwrap_or_else(PoisonError::into_inner).clone();
                let out = job(&agent, &routes);
                done.lock().unwrap_or_else(PoisonError::into_inner).push(out);
            });
        }
    }

    fn body(resp: &mut ureq::http::Response<ureq::Body>) -> Result<Vec<u8>, BlobError> {
        let mut out = Vec::new();
        resp.body_mut().as_reader().take(BLOB_MAX as u64 + 1).read_to_end(&mut out).map_err(|e| BlobError::Failed(e.to_string()))?;
        Ok(out)
    }

    impl BlobClient for HttpBlobs {
        fn put(&mut self, sha256: &str, bytes: Arc<Vec<u8>>) {
            let sha256 = sha256.to_owned();
            self.spawn(move |agent, routes| {
                let result = (|| {
                    let mut resp = agent
                        .put(&routes.put_url())
                        .header("Authorization", &routes.auth())
                        .header("Content-Type", "application/octet-stream")
                        .send(&bytes[..])
                        .map_err(|e| BlobError::Failed(e.to_string()))?;
                    let status = resp.status().as_u16();
                    let b = body(&mut resp)?;
                    if status == 200 || status == 201 { check_put(&sha256, bytes.len(), &b) } else { Err(status_error(status, &b)) }
                })();
                BlobDone::Put { sha256, result }
            });
        }

        fn get(&mut self, sha256: &str) {
            let sha256 = sha256.to_owned();
            self.spawn(move |agent, routes| {
                let result = (|| {
                    let mut resp = agent
                        .get(&routes.get_url(&sha256))
                        .header("Authorization", &routes.auth())
                        .call()
                        .map_err(|e| BlobError::Failed(e.to_string()))?;
                    let status = resp.status().as_u16();
                    let b = body(&mut resp)?;
                    if status == 200 { Ok(b) } else { Err(status_error(status, &b)) }
                })();
                BlobDone::Got { sha256, result }
            });
        }

        fn poll(&mut self) -> Vec<BlobDone> {
            std::mem::take(&mut *self.done.lock().unwrap_or_else(PoisonError::into_inner))
        }

        fn set_ticket(&mut self, ticket: &str) {
            let mut r = self.routes.lock().unwrap_or_else(PoisonError::into_inner);
            *r = r.renewed(ticket);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_bytes_are_found_by_their_name_and_other_bytes_are_refused() {
        let room = RoomBlobs::new();
        let b = Arc::new(b"some picture bytes".to_vec());
        let sha = keep(b.clone(), &room);
        assert!(is_sha256(&sha) && known(&sha).is_some_and(|k| *k == *b));
        assert!(!keep_checked(&sha256_hex(b"x"), b"y".to_vec(), &room), "bytes that are not the name are refused");
    }

    #[test]
    fn bytes_go_when_the_last_room_holding_them_closes() {
        let (a, b) = (RoomBlobs::new(), RoomBlobs::new());
        let sha = keep(Arc::new(b"held by two rooms".to_vec()), &a);
        keep(Arc::new(b"held by two rooms".to_vec()), &b);
        drop(a);
        assert!(known(&sha).is_some(), "the other room still holds them");
        drop(b);
        assert!(known(&sha).is_none(), "freed with the last room");
    }

    #[test]
    fn routes_never_show_the_ticket() {
        let r = BlobRoutes::new("https://c.example/live/blob/", "inst:7:1", "secret.ticket");
        assert!(!format!("{r:?}").contains("secret"));
        assert_eq!(r.get_url("ab"), "https://c.example/live/blob/inst:7:1/ab");
    }
}
