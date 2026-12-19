//! Comment @mentions on the desktop: what the craft_office page does for the web app
//! (`app/src/mentions.js`), done here over HTTPS with the udinCraft launcher's assist token.
//!
//! The launcher writes the token into the live session file (`--live-session`), under
//! `"assist"` (`{"token", "expiresAt", …}`), next to `server` and `fileId`, and renews it with the
//! ticket. The window re-reads the file every [`RELOAD`]: mentions are on while the presentation
//! is live and the file holds a usable token, and off otherwise ([`MentionIn::Host`]).
//!
//! Each `mention-search`, `-send` and `-share` goes to craft_office's token routes for the
//! session's file on a thread of its own ([`SEARCH_PATH`], [`NOTIFY_PATH`], [`SHARE_PATH`]; the
//! same bodies and answers as the page's `/apps/craft_office/mentions/*`), and the answer is read
//! as the page reads it: the same checks before a request, the same status codes, and the page's
//! answer message read by [`mention_wire::parse`], as the web app reads it. A token the server
//! refused (401) is never used again; the launcher renews into a new one. One difference from the
//! page: a refused or missing token is [`SIGNED_OUT`] (sign in through the launcher), not the
//! page's `session_expired`, which tells the user to reload a page the desktop does not have.
//!
//! Requests go only to the session's `server` (https; http only on this computer), the token only
//! in the [`TOKEN_HEADER`] header, and no redirect is followed. Neither the token nor what is sent
//! is logged; a failure logs its status.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use deckcraft_engine::model::MentionKind;
use deckcraft_ui_egui::mention_wire;
use deckcraft_ui_egui::mentions::{HostMentionFn, MentionIn, MentionOut, Note, SIGNED_OUT};
use serde_json::{Value, json};

/// The token routes, under the server's base URL. `index.php` works with and without pretty URLs.
pub const SEARCH_PATH: &str = "/index.php/apps/craft_office/assist/v1/mentions/search";
pub const NOTIFY_PATH: &str = "/index.php/apps/craft_office/assist/v1/mentions/notify";
pub const SHARE_PATH: &str = "/index.php/apps/craft_office/assist/v1/mentions/share";
/// The header the token goes in (never the URL, so it stays out of access logs).
pub const TOKEN_HEADER: &str = "X-Craft-Assist-Token";
/// How often the session file is read again for a renewed token.
const RELOAD: Duration = Duration::from_secs(2);
/// The page's request timeout (`TIMEOUT_MS`).
pub const TIMEOUT: Duration = Duration::from_secs(20);
/// Largest answer read: eight people or ten names with reasons.
const MAX_ANSWER_BYTES: u64 = 256 * 1024;

/// The page's caps (`LIMITS` in `mentions.js`, the same as the PHP routes), counted as JavaScript
/// counts a string's length (UTF-16 units).
const MAX_Q: usize = 64;
const MAX_COMMENT_ID: usize = 128;
const MAX_ANCHOR: usize = 512;
const MAX_MENTIONS: usize = 10;
const MAX_ID: usize = 254;
const MAX_LABEL: usize = 256;
/// The excerpt is cut to this many code points (the server cuts it to 300 anyway).
const MAX_EXCERPT: usize = 4000;
/// The most people a search answer keeps (the page's `slice(0, 8)`).
const MAX_PEOPLE: usize = 8;

/// A usable token, where to use it and for which file. No `Debug`: the token is a secret.
#[derive(Clone, PartialEq)]
pub struct Creds {
    pub server: String,
    pub token: String,
    pub file_id: u64,
}

/// The token in a live session file's `json`, if this window can use it at `now`: a server on
/// https (http only on this computer), the file's id, a token, and an expiry still ahead.
pub fn creds_from(json: &str, now: chrono::DateTime<chrono::Utc>) -> Option<Creds> {
    let v: Value = serde_json::from_str(json).ok()?;
    let server = v.get("server")?.as_str()?.trim_end_matches('/').to_string();
    if !server_allowed(&server) {
        return None;
    }
    let file_id = v.get("fileId")?.as_u64().filter(|id| *id > 0)?;
    let a = v.get("assist")?;
    let token = a.get("token")?.as_str()?.to_string();
    if token.is_empty() || token.len() > 4096 || !token.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
        return None;
    }
    let expires = chrono::DateTime::parse_from_rfc3339(a.get("expiresAt")?.as_str()?).ok()?;
    if expires.with_timezone(&chrono::Utc) <= now {
        return None;
    }
    Some(Creds { server, token, file_id })
}

/// https with a host, or http to this computer (a test server, the dev stack). No user info,
/// query or fragment.
pub fn server_allowed(server: &str) -> bool {
    let (rest, local_only) = if let Some(r) = server.strip_prefix("https://") {
        (r, false)
    } else if let Some(r) = server.strip_prefix("http://") {
        (r, true)
    } else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') || server.contains(['?', '#', ' ', '\\']) {
        return false;
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    !host.is_empty() && (!local_only || matches!(host, "localhost" | "127.0.0.1" | "::1"))
}

/// One request to a token route. No token in it: that goes beside it, into the header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// `GET` (search) or `POST` (notify, share).
    pub method: &'static str,
    pub url: String,
    /// The JSON body of a `POST`.
    pub body: Option<String>,
}

/// The HTTP layer: sends a [`Request`] with the token and gives the status and, for a 200, the
/// body; `Err` when no answer came (refused connection, timeout, an unreadable body).
pub type Http = Arc<dyn Fn(&Request, &str) -> Result<(u16, String), ()> + Send + Sync>;

/// JavaScript's `string.length`.
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// A query parameter's value, percent-encoded (RFC 3986 unreserved characters stay).
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The notify or share body for `note`, as the page builds it (`commentBody`), or `None` when the
/// page would refuse it as malformed.
fn comment_body(file_id: u64, note: &Note) -> Option<Value> {
    let n = note.mentions.len();
    if n == 0 || n > MAX_MENTIONS {
        return None;
    }
    let mut mentions = Vec::with_capacity(n);
    for m in &note.mentions {
        if js_len(&m.id) == 0 || js_len(&m.id) > MAX_ID || js_len(&m.label) > MAX_LABEL {
            return None;
        }
        let kind = match m.kind {
            MentionKind::User => "user",
            MentionKind::Email => "email",
        };
        mentions.push(json!({"kind": kind, "id": m.id, "label": m.label}));
    }
    let id = js_len(&note.comment_id);
    if id == 0 || id > MAX_COMMENT_ID || js_len(&note.anchor) > MAX_ANCHOR {
        return None;
    }
    let excerpt: String = note.excerpt.chars().take(MAX_EXCERPT).collect();
    Some(json!({"fileId": file_id, "commentId": note.comment_id, "mentions": mentions, "excerpt": excerpt, "anchor": note.anchor}))
}

/// The request for `out` on `creds`'s server and file, or `None` when the page would answer
/// `bad_request` without asking.
pub fn request(creds: &Creds, out: &MentionOut) -> Option<Request> {
    match out {
        MentionOut::Search { q, .. } => (js_len(q) <= MAX_Q).then(|| Request {
            method: "GET",
            url: format!("{}{SEARCH_PATH}?fileId={}&q={}", creds.server, creds.file_id, encode(q)),
            body: None,
        }),
        MentionOut::Send { note, .. } => Some(Request {
            method: "POST",
            url: format!("{}{NOTIFY_PATH}", creds.server),
            body: Some(comment_body(creds.file_id, note)?.to_string()),
        }),
        MentionOut::Share { note, .. } => {
            Some(Request { method: "POST", url: format!("{}{SHARE_PATH}", creds.server), body: Some(comment_body(creds.file_id, note)?.to_string()) })
        }
    }
}

/// An HTTP status as the page's error code (`errorCode`), except that signed out is the
/// desktop's [`SIGNED_OUT`].
#[must_use]
pub fn error_code(status: u16) -> &'static str {
    match status {
        // Signed out (the token expired or was refused), or the request token expired: the
        // launcher's sign-in gives a new one.
        401 | 412 => SIGNED_OUT,
        429 => "busy",
        400 => "bad_request",
        403 => "forbidden",
        404 => "not_found",
        _ => "unavailable",
    }
}

/// What a request for `out` was answered: the page's message, read as the web app reads it.
/// `refused` is set when the server refused the token (401).
pub struct Answer {
    pub message: MentionIn,
    pub refused: bool,
}

/// One request to the server, answered as the page would answer it.
pub fn ask(http: &Http, creds: &Creds, out: &MentionOut) -> Answer {
    let (id, kind) = match out {
        MentionOut::Search { id, .. } => (id, "mention-search"),
        MentionOut::Send { id, .. } => (id, "mention-send"),
        MentionOut::Share { id, .. } => (id, "mention-share"),
    };
    let fail = |error: &str| read(out, json!({"type": format!("deckcraft:{kind}-failed"), "id": id, "error": error}));
    let Some(req) = request(creds, out) else {
        return Answer { message: fail("bad_request"), refused: false };
    };
    let (status, body) = match http(&req, &creds.token) {
        Ok(answer) => answer,
        Err(()) => {
            log::warn!("mentions: {kind}: no answer from the server");
            return Answer { message: fail("unavailable"), refused: false };
        }
    };
    if status != 200 {
        log::warn!("mentions: {kind}: HTTP {status}");
        return Answer { message: fail(error_code(status)), refused: status == 401 };
    }
    let fields = serde_json::from_str::<Value>(&body).ok().filter(Value::is_object).and_then(|b| {
        let list = |key: &str| b.get(key).filter(|v| v.is_array()).cloned();
        match out {
            MentionOut::Search { .. } => {
                let people: Vec<Value> = list("people")?.as_array()?.iter().take(MAX_PEOPLE).cloned().collect();
                Some(json!({"people": people}))
            }
            MentionOut::Send { .. } => Some(json!({"sent": list("sent")?, "needShare": list("needShare")?, "skipped": list("skipped")?})),
            MentionOut::Share { .. } => Some(json!({"shared": list("shared")?, "sent": list("sent")?, "failed": list("failed")?})),
        }
    });
    let Some(mut message) = fields else {
        log::warn!("mentions: {kind}: an answer the page would not read");
        return Answer { message: fail("unavailable"), refused: false };
    };
    message["type"] = json!(format!("deckcraft:{kind}-result"));
    message["id"] = json!(id);
    Answer { message: read(out, message), refused: false }
}

/// The page's answer `message` as the web app reads it; a failure of `out` if it can't be read.
fn read(out: &MentionOut, message: Value) -> MentionIn {
    mention_wire::parse(&message.to_string()).unwrap_or_else(|| match out {
        MentionOut::Search { id, .. } => MentionIn::SearchFailed { id: id.clone() },
        MentionOut::Send { id, .. } => MentionIn::SendFailed { id: id.clone(), error: "unavailable".into() },
        MentionOut::Share { id, .. } => MentionIn::ShareFailed { id: id.clone(), error: "unavailable".into() },
    })
}

/// Where answers go: the window's [`deckcraft_ui_egui::mentions::HostMentions`], which it reads
/// each frame (and a repaint), or a test's list.
pub type Deliver = Arc<dyn Fn(MentionIn) + Send + Sync>;

/// The token in use and the ones the server refused.
#[derive(Default)]
struct Shared {
    creds: Option<Creds>,
    /// Tokens the server answered 401 to: never used again, even if the file still holds them.
    refused: Vec<String>,
}

/// The desktop mention host: give [`MentionNet::host`] to the window's services, and call
/// [`MentionNet::frame`] once a frame.
pub struct MentionNet {
    session: PathBuf,
    http: Http,
    deliver: Deliver,
    shared: Arc<Mutex<Shared>>,
    /// What the window was last told: mentions on or off.
    told: Option<bool>,
    last_read: Option<Instant>,
}

impl MentionNet {
    /// A host that reads its token from the live session file `session`.
    pub fn new(session: &Path, http: Http, deliver: Deliver) -> MentionNet {
        MentionNet { session: session.to_owned(), http, deliver, shared: Arc::default(), told: None, last_read: None }
    }

    /// The window's [`HostMentionFn`]: each message goes to the server on a thread of its own and
    /// its answer comes back through `deliver`. Without a usable token it is not sent
    /// ([`SIGNED_OUT`]).
    pub fn host(&self) -> HostMentionFn {
        let (shared, http, deliver) = (self.shared.clone(), self.http.clone(), self.deliver.clone());
        Box::new(move |out: &MentionOut| {
            let creds = lock(&shared).creds.clone().ok_or_else(|| SIGNED_OUT.to_owned())?;
            let (shared, http, deliver, out) = (shared.clone(), http.clone(), deliver.clone(), out.clone());
            std::thread::Builder::new()
                .name("mentions".into())
                .spawn(move || {
                    let answer = ask(&http, &creds, &out);
                    if answer.refused {
                        let mut s = lock(&shared);
                        s.refused.push(creds.token.clone());
                        if s.creds.as_ref().is_some_and(|c| c.token == creds.token) {
                            s.creds = None;
                        }
                    }
                    deliver(answer.message);
                })
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }

    /// Once a frame: re-reads the session file every [`RELOAD`], and tells the window when
    /// mentions turn on (the presentation is `live` and a token is usable) or off.
    pub fn frame(&mut self, live: bool, now: Instant) {
        if self.last_read.is_none_or(|t| now.duration_since(t) >= RELOAD) {
            self.last_read = Some(now);
            self.reload(chrono::Utc::now());
        }
        let on = live && lock(&self.shared).creds.is_some();
        if self.told != Some(on) {
            self.told = Some(on);
            (self.deliver)(MentionIn::Host { mentions: on, focus: None });
        }
    }

    fn reload(&mut self, now: chrono::DateTime<chrono::Utc>) {
        let found = read_creds(&self.session, now);
        let mut s = lock(&self.shared);
        s.creds = found.filter(|c| !s.refused.contains(&c.token));
        // Only the latest refusals matter: the launcher renews into a new token.
        let keep = s.refused.len().saturating_sub(8);
        s.refused.drain(..keep);
    }

    /// The next frame reads the session file again.
    #[cfg(test)]
    fn read_soon(&mut self) {
        self.last_read = None;
    }
}

fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read_creds(file: &Path, now: chrono::DateTime<chrono::Utc>) -> Option<Creds> {
    // A session file is small; a large one is not the launcher's.
    let meta = std::fs::metadata(file).ok()?;
    if meta.len() > 64 * 1024 {
        return None;
    }
    creds_from(&std::fs::read_to_string(file).ok()?, now)
}

/// The real HTTP layer: ureq with the platform's certificates, [`TIMEOUT`], no redirect followed
/// (the token must not travel to another address: a redirect is an answer, not a 200).
pub fn ureq_http() -> Http {
    let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .build()
        .into();
    Arc::new(move |req: &Request, token: &str| {
        let sent = match &req.body {
            Some(body) => agent
                .post(&req.url)
                .header(TOKEN_HEADER, token)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json")
                .send(body.as_str()),
            None => agent.get(&req.url).header(TOKEN_HEADER, token).header("Accept", "application/json").call(),
        };
        let mut res = sent.map_err(|_| ())?;
        let status = res.status().as_u16();
        if status != 200 {
            return Ok((status, String::new()));
        }
        let text = res.body_mut().with_config().limit(MAX_ANSWER_BYTES).read_to_string().map_err(|_| ())?;
        Ok((status, text))
    })
}

/// The answers' way into the window: its mention inbox, and a repaint so the frame reads them.
pub fn deliver_to(inbox: deckcraft_ui_egui::mentions::HostMentions, ctx: egui::Context) -> Deliver {
    Arc::new(move |message: MentionIn| {
        inbox.push(message);
        ctx.request_repaint();
    })
}

#[cfg(test)]
#[path = "mention_net_tests.rs"]
mod tests;
