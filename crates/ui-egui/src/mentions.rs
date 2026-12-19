//! Comment @mentions through the page that hosts DeckCraft (MN1, craft_office's
//! `docs/superpowers/specs/2026-12-16-comment-mentions-design.md`).
//!
//! - The page says `mentions: true` in its `deckcraft:host` message (never for a guest of a
//!   public link). Only then does `@` in a comment field open the picker.
//! - Typing after `@` asks the page for people (`deckcraft:mention-search`, debounced, the newest
//!   answer only). Choosing one (Enter, Tab, a click) puts `@<label> ` into the text and keeps the
//!   person for that field; Up and Down move, Escape closes.
//! - Once the comment is in the presentation, and in a live room once its step is over (the room
//!   took it), each person not told yet about that comment goes out in one
//!   `deckcraft:mention-send`. A person who cannot open the file comes back in `needShare`: the
//!   comments pane then asks "<name> can't open this file", with **Share and mention**
//!   (`deckcraft:mention-share`) and Cancel (the comment stays, nobody is told).
//! - `focusComment` in the `host` message opens the comments pane at that comment once the
//!   presentation that holds it is open.
//!
//! What goes over the page bridge is built and read by [`crate::mention_wire`] (the web shell posts
//! it; the desktop app reads its HTTP answers with it); this module keeps the state, which is
//! plain data so it is tested natively.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use deckcraft_model::{Mention, MentionKind};

/// The longest text after `@` that is searched for.
pub const MAX_QUERY_CHARS: usize = 64;
/// The most people the picker lists.
pub const MAX_PEOPLE: usize = 8;
/// The longest excerpt of the comment sent with a mention, in characters.
pub const MAX_EXCERPT_CHARS: usize = 300;
/// The most people one `mention-send` or `mention-share` names (the page's and server's limit).
pub const MAX_PER_SEND: usize = 10;
/// How long typing must pause before the page is asked.
pub const DEBOUNCE_SECS: f64 = 0.25;
/// How long a posted comment may wait for its live step before its mentions are dropped.
const SEND_WAIT_SECS: f64 = 300.0;

/// The picker's row: who, what the page says about them, and whether they can open the file now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub mention: Mention,
    /// The address, or "Nextcloud user".
    pub detail: String,
    /// False only when the page knows they cannot open this file now; unknown (`null` from the page) is true.
    pub access: bool,
}

/// A message for the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MentionOut {
    Search { id: String, q: String },
    Send { id: String, note: Note },
    Share { id: String, note: Note },
}

/// What a send or share is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub comment_id: String,
    pub mentions: Vec<Mention>,
    pub excerpt: String,
    pub anchor: String,
}

/// A message from the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MentionIn {
    /// The page's `host` message: whether it takes mentions, and a comment to open.
    Host {
        mentions: bool,
        focus: Option<String>,
    },
    Found {
        id: String,
        people: Vec<Person>,
    },
    SearchFailed {
        id: String,
    },
    Sent {
        id: String,
        /// The ids told (a user here may also be in `skipped` with `mail_failed`: told in
        /// Nextcloud, not emailed).
        sent: Vec<String>,
        need_share: Vec<Mention>,
        skipped: Vec<(String, String)>,
    },
    SendFailed {
        id: String,
        error: String,
    },
    Shared {
        id: String,
        shared: Vec<String>,
        /// The ids told after the share.
        sent: Vec<String>,
        failed: Vec<(String, String)>,
    },
    ShareFailed {
        id: String,
        error: String,
    },
}

/// [`crate::Services::host_mention`]: post a message to the page. An error means it did not
/// get it.
pub type HostMentionFn = Box<dyn FnMut(&MentionOut) -> Result<(), String>>;

/// What the page said since the last frame, shared between the web shell's listener and the app
/// (a cheap clone).
#[derive(Clone, Default)]
pub struct HostMentions(Arc<Mutex<Vec<MentionIn>>>);

impl HostMentions {
    pub fn push(&self, message: MentionIn) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(message);
    }

    pub(crate) fn take(&self) -> Vec<MentionIn> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The text after an `@` before the caret that the picker searches for: the `@`'s character
/// index and the query. `None` when the caret is not in one: no `@` at a word start within
/// [`MAX_QUERY_CHARS`], a line break or another `@` between, a query that starts or ends with a
/// space, or one that starts with a person already chosen (`chosen` labels). An email address
/// typed after the `@` (`@bob@x.org`) is one query, `bob@x.org`, so the page can offer the
/// address: the query then holds that one `@` and no space.
#[must_use]
pub fn active_query(text: &str, caret: usize, chosen: &[String]) -> Option<(usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    let caret = caret.min(chars.len());
    let from = caret.saturating_sub(MAX_QUERY_CHARS + 1);
    let starts = |i: usize| i == 0 || chars[i - 1].is_whitespace();
    let mut at = (from..caret).rev().find(|&i| chars[i] == '@' || chars[i] == '\n')?;
    let mut inner = false;
    if chars[at] == '@' && !starts(at) {
        // The `@` inside an address: the mention's `@` is the one that starts the word.
        at = (from..at).rev().find(|&i| chars[i] == '@' || chars[i].is_whitespace())?;
        inner = true;
    }
    if chars[at] != '@' || !starts(at) {
        return None;
    }
    let q: String = chars[at + 1..caret].iter().collect();
    if q.chars().count() > MAX_QUERY_CHARS
        || q.starts_with(char::is_whitespace)
        || q.ends_with(char::is_whitespace)
        || (inner && (q.starts_with('@') || q.contains(char::is_whitespace)))
    {
        return None;
    }
    if chosen.iter().any(|l| q == *l || q.starts_with(&format!("{l} "))) {
        return None;
    }
    Some((at, q))
}

/// Up to [`MAX_EXCERPT_CHARS`] of `text`, cut at a word with "…".
#[must_use]
pub fn excerpt(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_EXCERPT_CHARS {
        return text.to_owned();
    }
    let cut: String = text.chars().take(MAX_EXCERPT_CHARS - 1).collect();
    let cut = match cut.rfind(char::is_whitespace) {
        Some(i) if i > 0 => cut[..i].trim_end().to_owned(),
        _ => cut,
    };
    format!("{cut}…")
}

/// The page's anchor for a comment.
#[must_use]
pub fn anchor(comment_id: &str) -> String {
    format!("c:{comment_id}")
}

/// The open picker of one comment field.
#[derive(Clone, Debug)]
pub struct Picker {
    pub field: String,
    /// The `@`'s character index.
    pub start: usize,
    pub query: String,
    changed_at: f64,
    /// The search in flight or answered: its id and query.
    asked: Option<(String, String)>,
    pub people: Vec<Person>,
    pub selected: usize,
    /// Where the list was drawn last frame: a press there keeps the picker though the field loses
    /// focus.
    pub popup: Option<egui::Rect>,
}

/// A comment whose mentions wait until the comment is in the presentation (and the room).
#[derive(Clone, Debug)]
struct Waiting {
    doc: u64,
    note: Note,
    since: f64,
}

/// The "can't open this file" question for one person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub note: Note,
}

impl Prompt {
    /// The person it asks about.
    #[must_use]
    pub fn person(&self) -> &str {
        self.note.mentions.first().map_or("", |m| m.label.as_str())
    }
}

/// The app's mention state.
#[derive(Default)]
pub struct Mentions {
    /// The page takes mentions.
    on: bool,
    /// A comment the page asked to open (`focusComment`), until it is found.
    focus: Option<String>,
    /// The last `focusComment` the page sent: the same value again (a page restored from the
    /// back-forward cache, the closing `host` message) does not move the window.
    last_focus: Option<String>,
    pub picker: Option<Picker>,
    /// A field's `@` closed with Escape: the picker stays closed for that `@`.
    dismissed: Option<(String, usize)>,
    /// The people chosen in each field, until its comment is posted.
    drafts: HashMap<String, Vec<Mention>>,
    waiting: Vec<Waiting>,
    /// `(comment id, kind, id)` of every person already told about a comment.
    told: HashSet<(String, MentionKind, String)>,
    sends: HashMap<String, Note>,
    shares: HashMap<String, Note>,
    pub prompts: Vec<Prompt>,
    next: u64,
    /// Lines for the status bar.
    pub notices: Vec<String>,
}

/// Told when the page could not reach someone.
pub const SEND_FAILED_TEXT: &str = "The mention could not be sent: {error}";
/// The question for a person without access.
pub const CANT_OPEN_TEXT: &str = "{name} can't open this file";
pub const SHARE_AND_MENTION_TEXT: &str = "Share and mention";
pub const CANCEL_TEXT: &str = "Cancel";
/// Told after Share and mention.
pub const SHARED_TEXT: &str = "Shared with {name} and told them about your comment.";
pub const SHARE_FAILED_TEXT: &str = "Couldn't share with {name}: {error}";
/// Told when one person was skipped: `{error}` is [`skip_text`].
pub const NOT_TOLD_TEXT: &str = "{name} was not told: {error}";
pub const DISABLED_TEXT: &str = "mentions are turned off on this server";
pub const BAD_REQUEST_TEXT: &str = "the server did not accept the request";
pub const FORBIDDEN_TEXT: &str = "you are not allowed to do that";
pub const NOT_FOUND_TEXT: &str = "the file was not found";
pub const BUSY_TEXT: &str = "the server is busy, try again in a moment";
pub const UNAVAILABLE_TEXT: &str = "the server could not be reached";
pub const NO_SHARE_PERMISSION_TEXT: &str = "you are not allowed to share this file";
pub const MAIL_SHARE_OFF_TEXT: &str = "sharing by email is turned off on this server";
pub const SHARE_FAILED_REASON_TEXT: &str = "the file could not be shared";
pub const NOTIFY_FAILED_TEXT: &str = "the notification could not be delivered";
pub const MAIL_FAILED_TEXT: &str = "the email could not be sent";
pub const PASSWORD_REQUIRED_TEXT: &str = "this server needs a password on email shares, so share it from the Share panel";
pub const RATE_LIMITED_TEXT: &str = "they were already told about this file many times today, try again tomorrow";
pub const SESSION_EXPIRED_TEXT: &str = "your session ended, reload the page to sign in again";
/// The desktop's assist token is missing, expired or refused ([`SIGNED_OUT`]): there is no page
/// to reload, the launcher signs in again. Not in [`MENTION_TEXTS`] until craft-i18n has its
/// Indonesian row for `live::id` to follow; until then it shows in English.
pub const SIGNED_OUT_TEXT: &str = "you're signed out, sign in through udinCraft Launcher";
/// The desktop host's code for a missing or refused assist token (the page says
/// `session_expired` instead).
pub const SIGNED_OUT: &str = "signed_out";
/// A user told in Nextcloud whose email failed.
pub const NOT_EMAILED_TEXT: &str = "{name} was told in Nextcloud, but the email could not be sent.";
/// Share and mention: shared and told in Nextcloud, the email failed.
pub const SHARED_NOT_EMAILED_TEXT: &str = "Shared with {name} and told them in Nextcloud, but the email could not be sent.";
/// Share and mention: shared, but not told.
pub const SHARED_NOT_TOLD_TEXT: &str = "Shared with {name}, but they were not told: {error}";
/// The picker row of someone without access.
pub const NO_ACCESS_YET_TEXT: &str = "can't open this file yet";
/// The picker's accessible name.
pub const PEOPLE_TEXT: &str = "People to mention";
/// Every English line this module shows, for the translation catalogue.
pub const MENTION_TEXTS: &[&str] = &[
    SEND_FAILED_TEXT,
    CANT_OPEN_TEXT,
    SHARE_AND_MENTION_TEXT,
    CANCEL_TEXT,
    SHARED_TEXT,
    SHARE_FAILED_TEXT,
    NO_ACCESS_YET_TEXT,
    PEOPLE_TEXT,
    NOT_TOLD_TEXT,
    DISABLED_TEXT,
    BAD_REQUEST_TEXT,
    FORBIDDEN_TEXT,
    NOT_FOUND_TEXT,
    BUSY_TEXT,
    UNAVAILABLE_TEXT,
    NO_SHARE_PERMISSION_TEXT,
    MAIL_SHARE_OFF_TEXT,
    SHARE_FAILED_REASON_TEXT,
    NOTIFY_FAILED_TEXT,
    MAIL_FAILED_TEXT,
    PASSWORD_REQUIRED_TEXT,
    RATE_LIMITED_TEXT,
    SESSION_EXPIRED_TEXT,
    NOT_EMAILED_TEXT,
    SHARED_NOT_EMAILED_TEXT,
    SHARED_NOT_TOLD_TEXT,
];

fn tr(key: &str) -> &str {
    crate::live::tr(key)
}

impl Mentions {
    /// Whether `@` opens the picker: the page takes mentions.
    #[must_use]
    pub fn on(&self) -> bool {
        self.on
    }

    fn id(&mut self, kind: &str) -> String {
        self.next += 1;
        format!("mention-{kind}-{}", self.next)
    }

    /// The labels already chosen in `field`.
    #[must_use]
    pub fn chosen(&self, field: &str) -> Vec<String> {
        self.drafts.get(field).map(|d| d.iter().map(|m| m.label.clone()).collect()).unwrap_or_default()
    }

    /// The field's text and caret changed (`query` from [`active_query`], `None` without one).
    pub fn typed(&mut self, field: &str, query: Option<(usize, String)>, now: f64) {
        let Some((start, q)) = query.filter(|_| self.on) else {
            if self.picker.as_ref().is_some_and(|p| p.field == field) {
                self.picker = None;
            }
            if self.dismissed.as_ref().is_some_and(|(f, _)| f == field) {
                self.dismissed = None;
            }
            return;
        };
        if self.dismissed.as_ref().is_some_and(|(f, s)| f == field && *s == start) {
            return;
        }
        match self.picker.as_mut() {
            Some(p) if p.field == field && p.start == start => {
                if p.query != q {
                    p.query = q;
                    p.changed_at = now;
                }
            }
            _ => {
                self.picker =
                    Some(Picker { field: field.to_owned(), start, query: q, changed_at: now, asked: None, people: vec![], selected: 0, popup: None });
            }
        }
    }

    /// The search to post now: typing paused for [`DEBOUNCE_SECS`] on a query not asked yet.
    pub fn due_search(&mut self, now: f64) -> Option<MentionOut> {
        let p = self.picker.as_ref()?;
        if now - p.changed_at < DEBOUNCE_SECS || p.asked.as_ref().is_some_and(|(_, q)| *q == p.query) {
            return None;
        }
        let q = p.query.clone();
        let id = self.id("search");
        if let Some(p) = self.picker.as_mut() {
            p.asked = Some((id.clone(), q.clone()));
        }
        Some(MentionOut::Search { id, q })
    }

    /// When the next search falls due, for a repaint.
    #[must_use]
    pub fn search_due_in(&self, now: f64) -> Option<f64> {
        let p = self.picker.as_ref()?;
        (p.asked.as_ref().is_none_or(|(_, q)| *q != p.query)).then(|| (p.changed_at + DEBOUNCE_SECS - now).max(0.0))
    }

    /// Whether a posted comment's mentions still wait for it.
    #[must_use]
    pub fn waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// Up (-1) or Down (+1) in the list.
    pub fn step(&mut self, delta: i32) {
        if let Some(p) = self.picker.as_mut()
            && !p.people.is_empty()
        {
            let n = p.people.len() as i32;
            p.selected = (p.selected as i32 + delta).rem_euclid(n) as usize;
        }
    }

    /// Escape: the picker closes and stays closed for this `@`.
    pub fn dismiss(&mut self) {
        if let Some(p) = self.picker.take() {
            self.dismissed = Some((p.field, p.start));
        }
    }

    /// Choose row `row` (or the selected one): `@query` becomes `@label ` in `text`, the person is
    /// kept for the field, and the caret's new character index is returned.
    pub fn choose(&mut self, row: Option<usize>, text: &mut String) -> Option<usize> {
        let p = self.picker.as_ref()?;
        let person = p.people.get(row.unwrap_or(p.selected))?.clone();
        let (field, start, len) = (p.field.clone(), p.start, 1 + p.query.chars().count());
        let mut chars: Vec<char> = text.chars().collect();
        if start + len > chars.len() {
            return None;
        }
        let insert: Vec<char> = format!("@{} ", person.mention.label).chars().collect();
        let caret = start + insert.len();
        chars.splice(start..start + len, insert);
        *text = chars.into_iter().collect();
        let draft = self.drafts.entry(field).or_default();
        if !draft.iter().any(|m| m.kind == person.mention.kind && m.id == person.mention.id) {
            draft.push(person.mention);
        }
        self.picker = None;
        Some(caret)
    }

    /// The people the comment posted from `field` mentions: those chosen there that `text` still
    /// shows. The field's choices are cleared.
    pub fn take_draft(&mut self, field: &str, text: &str) -> Vec<Mention> {
        if self.picker.as_ref().is_some_and(|p| p.field == field) {
            self.picker = None;
        }
        Mention::kept_in(text, &self.drafts.remove(field).unwrap_or_default())
    }

    /// A field was left without posting: its choices go.
    pub fn forget(&mut self, field: &str) {
        self.drafts.remove(field);
    }

    /// The comment `comment_id` with `mentions` was posted into presentation `doc`: its mentions
    /// go out once it is there ([`Self::due_sends`]).
    pub fn posted(&mut self, doc: u64, comment_id: &str, text: &str, mentions: Vec<Mention>, now: f64) {
        if !self.on || mentions.is_empty() {
            return;
        }
        let note = Note { comment_id: comment_id.to_owned(), mentions, excerpt: excerpt(text), anchor: anchor(comment_id) };
        self.waiting.push(Waiting { doc, note, since: now });
    }

    /// The sends due now. `committed(doc, comment id)` says whether the comment is in that
    /// presentation and no step of this window for it is still on its way (live: the room took
    /// it). Each person goes out once per comment; one that waited too long is dropped.
    pub fn due_sends(&mut self, committed: &dyn Fn(u64, &str) -> bool, now: f64) -> Vec<MentionOut> {
        let mut out = vec![];
        let waiting = std::mem::take(&mut self.waiting);
        for w in waiting {
            if !committed(w.doc, &w.note.comment_id) {
                if now - w.since < SEND_WAIT_SECS {
                    self.waiting.push(w);
                } else {
                    log::warn!("mentions: a comment did not reach the presentation; its mentions were not sent");
                }
                continue;
            }
            let fresh: Vec<Mention> =
                w.note.mentions.iter().filter(|m| self.told.insert((w.note.comment_id.clone(), m.kind, m.id.clone()))).cloned().collect();
            if fresh.is_empty() {
                continue;
            }
            // The page takes at most [`MAX_PER_SEND`] people in one message.
            for chunk in fresh.chunks(MAX_PER_SEND) {
                let note = Note { mentions: chunk.to_vec(), ..w.note.clone() };
                let id = self.id("send");
                self.sends.insert(id.clone(), note.clone());
                out.push(MentionOut::Send { id, note });
            }
        }
        out
    }

    /// Share and mention for prompt `i`.
    pub fn share(&mut self, i: usize) -> Option<MentionOut> {
        if i >= self.prompts.len() {
            return None;
        }
        let note = self.prompts.remove(i).note;
        let id = self.id("share");
        self.shares.insert(id.clone(), note.clone());
        Some(MentionOut::Share { id, note })
    }

    /// Cancel for prompt `i`: the comment stays, the person is not told.
    pub fn cancel(&mut self, i: usize) {
        if i < self.prompts.len() {
            self.prompts.remove(i);
        }
    }

    /// A message could not be posted: what it asked for is undone so it reads as not sent.
    pub fn not_posted(&mut self, out: &MentionOut, error: &str) {
        match out {
            MentionOut::Search { .. } => {}
            MentionOut::Send { id, .. } => self.answer(MentionIn::SendFailed { id: id.clone(), error: error.to_owned() }),
            MentionOut::Share { id, .. } => self.answer(MentionIn::ShareFailed { id: id.clone(), error: error.to_owned() }),
        }
    }

    /// A comment the page asked to open, if one waits.
    #[must_use]
    pub fn focus(&self) -> Option<&str> {
        self.focus.as_deref()
    }

    pub fn focused(&mut self) {
        self.focus = None;
    }

    /// Take one message from the page.
    pub fn answer(&mut self, message: MentionIn) {
        match message {
            MentionIn::Host { mentions, focus } => {
                self.on = mentions;
                if !mentions {
                    self.picker = None;
                }
                if let Some(f) = focus.filter(|f| self.last_focus.as_ref() != Some(f)) {
                    self.last_focus = Some(f.clone());
                    self.focus = f.strip_prefix("c:").map(str::to_owned);
                }
            }
            MentionIn::Found { id, people } => {
                if let Some(p) = self.picker.as_mut()
                    && p.asked.as_ref().is_some_and(|(a, _)| *a == id)
                {
                    p.people = people.into_iter().take(MAX_PEOPLE).collect();
                    p.selected = 0;
                }
            }
            MentionIn::SearchFailed { id } => {
                if let Some(p) = self.picker.as_mut()
                    && p.asked.as_ref().is_some_and(|(a, _)| *a == id)
                {
                    p.people.clear();
                }
            }
            MentionIn::Sent { id, sent, need_share, skipped } => {
                let Some(note) = self.sends.remove(&id) else { return };
                for (who, why) in skipped {
                    log::info!("mentions: a person was not told: {why}");
                    let Some(m) = note.mentions.iter().find(|m| m.id == who) else { continue };
                    // A user in `sent` whose mail failed was told in Nextcloud: not a failed mention.
                    if why == "mail_failed" && sent.contains(&who) {
                        self.notices.push(tr(NOT_EMAILED_TEXT).replace("{name}", &m.label));
                    } else if let Some(text) = skip_text(&why) {
                        self.notices.push(tr(NOT_TOLD_TEXT).replace("{name}", &m.label).replace("{error}", tr(text)));
                    }
                }
                for m in need_share {
                    let Some(m) = note.mentions.iter().find(|n| n.kind == m.kind && n.id == m.id).cloned() else { continue };
                    let prompt = Prompt { note: Note { mentions: vec![m], ..note.clone() } };
                    if !self.prompts.contains(&prompt) {
                        self.prompts.push(prompt);
                    }
                }
            }
            MentionIn::SendFailed { id, error } => {
                let Some(note) = self.sends.remove(&id) else { return };
                // Not sent: a later post of the same comment may tell them.
                for m in &note.mentions {
                    self.told.remove(&(note.comment_id.clone(), m.kind, m.id.clone()));
                }
                self.notices.push(tr(SEND_FAILED_TEXT).replace("{error}", tr(error_text(&error))));
            }
            MentionIn::Shared { id, shared, sent, failed } => {
                let Some(note) = self.shares.remove(&id) else { return };
                for m in &note.mentions {
                    let why = failed.iter().find(|(f, _)| *f == m.id).map(|(_, w)| w.as_str());
                    let (was_shared, told) = (shared.contains(&m.id), sent.contains(&m.id));
                    let line = match why {
                        // Told in Nextcloud, only the email failed: shared and mentioned.
                        Some("mail_failed") if told => tr(SHARED_NOT_EMAILED_TEXT).replace("{name}", &m.label),
                        // Shared, but telling them failed (too often today, the notification, the mail).
                        Some(w) if was_shared => tr(SHARED_NOT_TOLD_TEXT).replace("{name}", &m.label).replace("{error}", tr(error_text(w))),
                        Some(w) => tr(SHARE_FAILED_TEXT).replace("{name}", &m.label).replace("{error}", tr(error_text(w))),
                        None if was_shared => tr(SHARED_TEXT).replace("{name}", &m.label),
                        None => continue,
                    };
                    self.notices.push(line);
                }
            }
            MentionIn::ShareFailed { id, error } => {
                let Some(note) = self.shares.remove(&id) else { return };
                for m in &note.mentions {
                    self.notices.push(tr(SHARE_FAILED_TEXT).replace("{name}", &m.label).replace("{error}", tr(error_text(&error))));
                }
            }
        }
    }
}

/// The page's error code as a plain sentence (an English key): a call that failed
/// (`disabled`, `bad_request`, `forbidden`, `not_found`, `busy`, `unavailable`) or a share that
/// failed (`no_share_permission`, `mail_share_off`, `share_failed`, and a share whose
/// notification or mail did not go out: `notify_failed`, `mail_failed`). Anything else reads as
/// unavailable; `password_required`, `rate_limited` and `session_expired` are the server's final
/// codes (craft_office MN1 review fixes), and [`SIGNED_OUT`] the desktop host's.
#[must_use]
pub fn error_text(code: &str) -> &'static str {
    match code {
        "disabled" => DISABLED_TEXT,
        "bad_request" => BAD_REQUEST_TEXT,
        "forbidden" => FORBIDDEN_TEXT,
        "not_found" => NOT_FOUND_TEXT,
        "busy" => BUSY_TEXT,
        "no_share_permission" => NO_SHARE_PERMISSION_TEXT,
        "mail_share_off" => MAIL_SHARE_OFF_TEXT,
        "share_failed" => SHARE_FAILED_REASON_TEXT,
        "password_required" => PASSWORD_REQUIRED_TEXT,
        "rate_limited" => RATE_LIMITED_TEXT,
        "session_expired" => SESSION_EXPIRED_TEXT,
        SIGNED_OUT => SIGNED_OUT_TEXT,
        "notify_failed" => NOTIFY_FAILED_TEXT,
        "mail_failed" => MAIL_FAILED_TEXT,
        _ => UNAVAILABLE_TEXT,
    }
}

/// Why one person was skipped, when it is worth telling: the notification or the email did not
/// go out, or they were told about this file too often today. `self`, `invalid` and
/// `already_sent` are not told.
#[must_use]
pub fn skip_text(reason: &str) -> Option<&'static str> {
    match reason {
        "notify_failed" => Some(NOTIFY_FAILED_TEXT),
        "rate_limited" => Some(RATE_LIMITED_TEXT),
        "mail_failed" => Some(MAIL_FAILED_TEXT),
        _ => None,
    }
}

#[cfg(test)]
#[path = "mentions_tests.rs"]
mod tests;
