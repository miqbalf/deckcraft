//! Exclusive steps (design 2026-12-04, section 2.10 and the owner's section 12): every command
//! the room does not share as it goes runs as a **step**. The room's step lock is asked for
//! (scope `doc/step`), the other editors pause and drain, the command runs once on the whole
//! deck, and its change (free writes plus [`crate::extras`] values) goes out as the step's one
//! fenced op. Nothing is greyed out while the room takes steps.
//!
//! The transport (lock, drain, fence, take-back, the pause of the other windows) is craft-live's
//! (`LiveEditing::step_*`). This module drives it for DeckCraft: the queue of step commands, the
//! run on `Drained`, the failures worded for the person, and the texts the window shows.

use std::sync::Arc;

use craft_collab::Hub;
use craft_live::step::{LockAnswer, StepFailure, StepSent, StepUndo};
use deckcraft_engine::Session;
use serde_json::{Value, json};

use crate::app::DeckApp;
use crate::session::{DeckLive, Notice, READ_ONLY_TEXT};

/// The holder's step did not happen (timeout, lost lock, lost link, relay error): design 4.1.
pub const STEP_FAILED_TEXT: &str = "That change could not be made, try again.";
/// The step's op is larger than the room takes.
pub const STEP_TOO_LARGE_TEXT: &str = "That change is too large to make while others are editing.";
/// No link when the step was asked for or sent.
pub const STEP_OFFLINE_TEXT: &str = "This change needs the connection to the other editors. Try again once you are reconnected.";
/// Steps are off because an editor of an older build is in the room (design row 18).
pub const OLD_PEER_TEXT: &str =
    "This feature is paused because someone in the file uses an older or different version of the editor. It works again when they reload.";
/// The holder waits for another editor's step.
pub const STEP_WAITING_TEXT: &str = "Waiting for {name}'s change…";
/// The holder's own step takes longer than 400 ms.
pub const STEP_MAKING_TEXT: &str = "Making this change for everyone…";
/// What a paused editor sees.
pub const STEP_PAUSED_TEXT: &str = "{name} is changing {what}… You can edit again in a moment.";
/// A pause longer than 3 s.
pub const STEP_STILL_TEXT: &str = "Still waiting for {name}'s change. Your commands are kept.";
/// Announced when a pause ends with the step in.
pub const STEP_LANDED_TEXT: &str = "Updated. You can keep editing.";
/// Announced when a pause ends without it.
pub const STEP_RESUMED_TEXT: &str = "You can keep editing.";
/// Why typing, editing keys and drags are not taken while another editor's step runs (they
/// would land out of order with the commands kept meanwhile, review I4).
pub const STEP_HOLD_TEXT: &str = "Wait a moment: another editor's change is being made.";
/// A step command or a kept command whose slide or shapes are gone by the time it can run.
pub const TARGET_GONE_TEXT: &str = "What this change was for is gone, so it was not made.";
/// Undo or Redo of a step that someone else changed since (design row 15): `{what}`.
pub const UNDO_CONFLICT_TEXT: &str = "This Undo would change {what}, which someone else has changed since. It wasn't undone.";

/// `{what}` for each step kind DeckCraft names.
pub const WHAT_DESIGN: &str = "the slide design";
pub const WHAT_TABLE: &str = "a table";
pub const WHAT_PICTURE: &str = "a picture";
pub const WHAT_REVIEW: &str = "comments and changes";
pub const WHAT_DOCUMENT: &str = "the presentation";

/// Every English key this module adds, for the translation catalogue.
pub const STEP_TEXTS: &[&str] = &[
    STEP_FAILED_TEXT,
    STEP_TOO_LARGE_TEXT,
    STEP_OFFLINE_TEXT,
    OLD_PEER_TEXT,
    STEP_WAITING_TEXT,
    STEP_MAKING_TEXT,
    STEP_PAUSED_TEXT,
    STEP_STILL_TEXT,
    STEP_LANDED_TEXT,
    STEP_RESUMED_TEXT,
    STEP_HOLD_TEXT,
    TARGET_GONE_TEXT,
    UNDO_CONFLICT_TEXT,
    WHAT_DESIGN,
    WHAT_TABLE,
    WHAT_PICTURE,
    WHAT_REVIEW,
    WHAT_DOCUMENT,
];

/// How many step commands may wait behind the one that runs.
pub const STEP_QUEUE: usize = 64;

/// `{what}` for a step of `kind` (the relay's `kind` code, from [`crate::gate::kind_of`]).
#[must_use]
pub fn what_of(kind: &str) -> &'static str {
    match kind {
        "design" => WHAT_DESIGN,
        "table" => WHAT_TABLE,
        "picture" => WHAT_PICTURE,
        "review" => WHAT_REVIEW,
        _ => WHAT_DOCUMENT,
    }
}

/// [`UNDO_CONFLICT_TEXT`] for `what` (English; the window translates the filled line).
#[must_use]
pub fn undo_conflict_text(what: &str) -> String {
    UNDO_CONFLICT_TEXT.replace("{what}", what)
}

/// What a command acts on, taken when the person gave it (review I3): the slide by id and the
/// selection as it was. Restored before the command runs, later, as a step or a kept command.
#[derive(Clone, Debug)]
pub struct Target {
    slide: Option<deckcraft_model::SlideId>,
    sel: Option<deckcraft_engine::Selection>,
}

impl Target {
    /// The target of document `doc` in `session` now.
    #[must_use]
    pub fn capture(session: &Session, doc: u64) -> Target {
        let st = session.documents().iter().find(|d| d.uid == doc);
        Target { slide: st.and_then(|d| d.doc.slides.get(d.selection.slide).map(|s| s.id)), sel: st.map(|d| d.selection.clone()) }
    }

    /// Put it back on document `doc`. `Err` when its slide, or a shape it names, is gone.
    ///
    /// # Errors
    /// [`TARGET_GONE_TEXT`].
    pub fn restore(&self, session: &mut Session, doc: u64) -> Result<(), &'static str> {
        let (Some(slide), Some(sel)) = (self.slide, self.sel.as_ref()) else { return Ok(()) };
        let Some(st) = session.document_mut(doc) else { return Err(TARGET_GONE_TEXT) };
        let Some(i) = st.doc.slides.iter().position(|s| s.id == slide) else { return Err(TARGET_GONE_TEXT) };
        let Some(on) = st.doc.slides.get(i) else { return Err(TARGET_GONE_TEXT) };
        let mut named: Vec<deckcraft_model::ShapeId> = sel.shapes.clone();
        named.extend(sel.text.as_ref().filter(|t| !t.notes).map(|t| t.shape));
        named.extend(sel.cells.map(|c| c.0));
        if named.iter().any(|id| on.shape(*id).is_none()) {
            return Err(TARGET_GONE_TEXT);
        }
        let mut sel = sel.clone();
        sel.slide = i;
        sel.slides.retain(|id| st.doc.slides.iter().any(|s| s.id == *id));
        st.selection = sel;
        Ok(())
    }
}

/// The text a failed step gives the person, with the room's reason when steps are off.
#[must_use]
pub fn failure_text(why: StepFailure, off_reason: Option<&str>, id: &str) -> &'static str {
    match why {
        StepFailure::TooLarge => STEP_TOO_LARGE_TEXT,
        StepFailure::Offline => STEP_OFFLINE_TEXT,
        StepFailure::ReadOnly => READ_ONLY_TEXT,
        StepFailure::Unavailable | StepFailure::NoRight => steps_off_text(off_reason, id),
        StepFailure::GaveUp
        | StepFailure::Timeout
        | StepFailure::LockLost
        | StepFailure::LinkLost
        | StepFailure::ReplicaBroken
        | StepFailure::Retry
        | StepFailure::NotShared
        | StepFailure::Rate
        | StepFailure::Unsettled => STEP_FAILED_TEXT,
    }
}

/// Why a step command is refused while the room takes no steps: an older editor in the room
/// (row 18), else today's text for the command (design 6.3: off at any layer, no saver, no step
/// right all read as before steps existed).
#[must_use]
pub fn steps_off_text(reason: Option<&str>, id: &str) -> &'static str {
    match reason {
        Some(craft_collab::REASON_OLD_PEER) => OLD_PEER_TEXT,
        _ if crate::gate::was_media(id) => crate::gate::MEDIA_TEXT,
        _ => crate::gate::NOT_YET_TEXT,
    }
}

/// Where this window's own step command stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Asked for the lock; no grant yet (maybe waiting behind another editor's step).
    Asked,
    /// Granted; waiting for the drain.
    Granted,
    /// Ran and sent; waiting for the room to order it.
    Submitted,
}

/// The step command this window drives.
#[derive(Clone, Debug)]
pub(crate) struct Driving {
    pub id: String,
    pub params: Value,
    /// What it acts on, as the person gave it.
    pub target: Target,
    pub phase: Phase,
    /// The holder of the step this one waits behind, by display name.
    pub holder: Option<String>,
}

/// The media bytes over [`crate::blob::INLINE_MAX`] a command's parameters carry: `data`
/// (base64), a photo album's `pictures[].data`, and on the desktop a `path` to read.
fn large_media(params: &Value) -> Vec<Arc<Vec<u8>>> {
    let mut out = Vec::new();
    let mut one = |v: &Value| {
        let bytes = match (v.get("data").and_then(Value::as_str), v.get("path").and_then(Value::as_str)) {
            (Some(d), _) => deckcraft_engine::cmd::base64_decode(d),
            #[cfg(not(target_arch = "wasm32"))]
            (None, Some(p)) => std::fs::read(p).ok(),
            _ => None,
        };
        if let Some(b) = bytes.filter(|b| b.len() > crate::blob::INLINE_MAX) {
            out.push(Arc::new(b));
        }
    };
    one(params);
    if let Some(list) = params.get("pictures").and_then(Value::as_array) {
        list.iter().for_each(&mut one);
    }
    out
}

/// What `run` answers for a step command that has not run yet: it runs once the room drained,
/// and its outcome comes as a notice when it fails.
#[must_use]
pub fn pending() -> Value {
    json!({"step": "pending"})
}

impl<H: Hub> DeckLive<H> {
    /// Run `id` as a step: asked for now when none is open, else queued behind it.
    pub(crate) fn start_step(&mut self, session: &mut Session, id: &str, params: &Value) -> Result<Value, String> {
        let target = Target::capture(session, self.map.doc);
        self.start_step_at(session, id, params, target)
    }

    /// [`DeckLive::start_step`] on `target`, taken when the person gave the command.
    pub(crate) fn start_step_at(&mut self, session: &mut Session, id: &str, params: &Value, target: Target) -> Result<Value, String> {
        // Large media go to the room's blob store before the lock is asked for (design 2.8).
        let uploading = self.upload_first(params);
        if uploading || self.step.is_some() || !self.queued.is_empty() {
            if self.queued.len() >= STEP_QUEUE {
                return Err(STEP_FAILED_TEXT.to_owned());
            }
            self.queued.push_back((id.to_owned(), params.clone(), target));
            return Ok(pending());
        }
        let notices = self.map.notices.len();
        self.begin(id, params, target);
        match self.advance(session) {
            Some(Err(e)) => {
                // Answered here: the caller shows it, so the notice for a later answer goes.
                if self.map.notices.len() > notices && self.map.notices.last().is_some_and(|n| n.text == e) {
                    self.map.notices.pop();
                }
                Err(e)
            }
            Some(r) => r,
            None => match self.step_failed.take() {
                Some(why) => {
                    if self.map.notices.last().is_some_and(|n| n.text == why) {
                        self.map.notices.pop();
                    }
                    Err(why)
                }
                None => Ok(pending()),
            },
        }
    }

    fn begin(&mut self, id: &str, params: &Value, target: Target) {
        let kind = crate::gate::kind_of(id);
        self.core.step_request(kind, crate::gate::slow(id));
        self.step = Some(Driving { id: id.to_owned(), params: params.clone(), target, phase: Phase::Asked, holder: None });
    }

    /// Drive the steps as far as the room's answers go: run the command once the room drained,
    /// end the step at its last word, then start the next queued command. The result of a
    /// command that ran in this call, for the `run` on the stack.
    pub(crate) fn advance(&mut self, session: &mut Session) -> Option<Result<Value, String>> {
        let mut ran = None;
        for _ in 0..(STEP_QUEUE * 4) {
            if self.step.is_none() {
                if !self.pending_puts.is_empty() || session.remote_busy(self.map.doc) || !self.map.held.is_empty() {
                    // Bytes on their way to the blob store, or a gesture holding a remote change.
                    // The next command's bytes are still on their way to the blob store.
                    break;
                }
                match self.queued.pop_front() {
                    Some((id, params, target)) => {
                        if self.allows(&id).is_ok() {
                            self.begin(&id, &params, target);
                        } else {
                            let why = self.allows(&id).err().unwrap_or(STEP_FAILED_TEXT);
                            self.tell_failure(why);
                        }
                        continue;
                    }
                    None => break,
                }
            }
            let Some(answer) = self.core.step_poll() else { break };
            let phase = self.step.as_ref().map_or(Phase::Asked, |d| d.phase);
            match answer {
                LockAnswer::Busy { holder } => {
                    if let Some(d) = self.step.as_mut() {
                        d.holder = Some(holder);
                    }
                }
                LockAnswer::Granted { .. } => {
                    if let Some(d) = self.step.as_mut() {
                        (d.phase, d.holder) = (Phase::Granted, None);
                    }
                }
                LockAnswer::Drained { .. } => {
                    let r = self.run_step(session);
                    if ran.is_none() {
                        ran = Some(r);
                    }
                }
                LockAnswer::Ordered { .. } => {
                    if phase == Phase::Submitted {
                        self.step = None;
                    }
                }
                LockAnswer::Failed(why) => {
                    let id = self.step.take().map(|d| d.id).unwrap_or_default();
                    log::info!("deckcraft-live: the step {id} did not happen: {}", why.code());
                    let text = failure_text(why, self.core.steps_off_reason(), &id);
                    self.tell_failure(text);
                }
            }
        }
        ran
    }

    /// A failure the person is told once, and the `run` still on the stack answers with.
    fn tell_failure(&mut self, text: &str) {
        self.step_failed = Some(text.to_owned());
        self.map.notices.push(Notice { text: text.to_owned(), restore: None });
    }

    /// The room drained: what was typed before goes out on its own, the command runs once on the
    /// whole deck, and its change goes to the room as the step's one op.
    fn run_step(&mut self, session: &mut Session) -> Result<Value, String> {
        let Some(d) = self.step.clone() else { return Ok(Value::Null) };
        // Typing from before the step is its own edit (and its own undo step).
        self.flush(session);
        if self.activate(session).is_err() {
            self.core.step_release(None);
            self.step = None;
            return Err(STEP_FAILED_TEXT.to_owned());
        }
        // A remote change held for a gesture lands first, so the command runs on the room's deck
        // (review M6).
        let now = self.now();
        self.after(session, now);
        if session.remote_busy(self.map.doc) || !self.map.held.is_empty() || self.map.resync_wanted {
            // A drag or a composition of this window still holds a remote change: the command
            // would run on a deck that is not the room's. The lock goes back and the command waits
            // for the gesture to end, first in line (review M6).
            self.core.step_release(None);
            while self.core.step_poll().is_some() {}
            self.step = None;
            self.queued.push_front((d.id.clone(), d.params.clone(), d.target.clone()));
            return Ok(pending());
        }
        // On what the person acted on, not what is selected now (review I3).
        if let Err(why) = d.target.restore(session, self.map.doc) {
            self.core.step_release(None);
            while self.core.step_poll().is_some() {}
            self.step = None;
            self.tell_failure(why);
            return Err(why.to_owned());
        }
        self.map.refused = None;
        self.map.stepping = true;
        self.map.step_kind = Some(crate::gate::kind_of(&d.id));
        let result = session.execute(&d.id, &d.params).map_err(|e| e.to_string());
        let now = self.now();
        let sent = {
            let mut app = DeckApp { session, map: &mut self.map, now };
            self.core.step_flush(&mut app, StepUndo::Untracked)
        };
        self.map.stepping = false;
        self.after(session, now);
        match sent {
            Ok(StepSent::Sent { .. }) => {
                if let Some(d) = self.step.as_mut() {
                    d.phase = Phase::Submitted;
                }
            }
            Ok(StepSent::Unchanged) => self.step = None,
            Err(e) => {
                self.step = None;
                let why = e.why();
                log::info!("deckcraft-live: the step {} was not sent: {}", d.id, why.code());
                let text = match (why, self.map.refused.take()) {
                    (StepFailure::NotShared, Some(r)) => {
                        log::warn!("deckcraft-live: the step {} was refused: {r}", d.id);
                        STEP_FAILED_TEXT
                    }
                    (w, _) => failure_text(w, self.core.steps_off_reason(), &d.id),
                };
                self.tell_failure(text);
                return Err(text.to_owned());
            }
        }
        match &result {
            Ok(v) => {
                if let Some(text) = v.get("notice").and_then(Value::as_str) {
                    self.map.notices.push(Notice { text: text.to_owned(), restore: None });
                }
            }
            // The command's own error (a bad file, nothing selected): told, as outside live
            // (review I2). A `run` still on the stack answers with it and takes the notice back.
            Err(e) => self.tell_failure(e),
        }
        result
    }

    /// The room's blob store client ([`crate::blob`]): media over the inline size go through it.
    pub fn set_blob_client(&mut self, client: Box<dyn crate::blob::BlobClient>) {
        self.blobs = Some(client);
    }

    /// A fresh ticket for the blob store too.
    pub fn renew_blob_ticket(&mut self, ticket: &str) {
        if let Some(c) = self.blobs.as_mut() {
            c.set_ticket(ticket);
        }
    }

    /// Start uploading the large media bytes `params` carry; whether any is still on its way.
    fn upload_first(&mut self, params: &Value) -> bool {
        let Some(client) = self.blobs.as_mut() else { return false };
        for bytes in large_media(params) {
            if bytes.len() > crate::blob::BLOB_MAX {
                continue;
            }
            let sha = crate::blob::keep(Arc::clone(&bytes), &self.room_blobs);
            if self.map.stored.contains(&sha) || self.pending_puts.contains(&sha) {
                continue;
            }
            client.put(&sha, bytes);
            self.pending_puts.insert(sha);
        }
        !self.pending_puts.is_empty()
    }

    /// The blob store's answers, and downloads of the bytes the room names that this window lacks;
    /// once some arrive, the deck is rebuilt with them.
    pub(crate) fn poll_blobs(&mut self, session: &mut Session) {
        let now = self.now();
        let Some(client) = self.blobs.as_mut() else { return };
        let mut fetched = false;
        for done in client.poll() {
            match done {
                crate::blob::BlobDone::Put { sha256, result } => {
                    self.pending_puts.remove(&sha256);
                    match result {
                        Ok(()) => {
                            self.map.stored.insert(sha256);
                        }
                        // The step goes with the bytes inline, under the room's step size.
                        Err(e) => log::warn!("deckcraft-live: a media upload failed: {e}"),
                    }
                }
                crate::blob::BlobDone::Got { sha256, result } => {
                    if result.is_ok_and(|bytes| crate::blob::keep_checked(&sha256, bytes, &self.room_blobs)) {
                        self.gets.remove(&sha256);
                        fetched = true;
                    } else {
                        self.gets.insert(sha256, now + 2_000.0);
                    }
                }
            }
        }
        if let Some(replica) = self.core.live().doc() {
            // Bytes another room of this process fetched are held for this one too, so they stay
            // while it reads them.
            for sha in crate::extras::stored_names(replica.extras()) {
                crate::blob::hold(&sha, &self.room_blobs);
            }
            for sha in crate::extras::unresolved(replica.extras()) {
                if self.gets.get(&sha).is_none_or(|at| now >= *at) {
                    client.get(&sha);
                    self.gets.insert(sha, f64::INFINITY);
                }
            }
        }
        if fetched && let Some(replica) = self.core.live().doc() {
            let mut app = DeckApp { session, map: &mut self.map, now };
            if let Err(e) = craft_live::LiveApp::resync(&mut app, replica) {
                log::warn!("deckcraft-live: the deck with the fetched media did not land: {e}");
            }
        }
    }

    /// This window's own step command that has not finished, if one is: its id and, while it
    /// waits behind another editor's step, that editor's display name.
    #[must_use]
    pub fn step_waiting(&self) -> Option<(&str, Option<&str>)> {
        self.step.as_ref().map(|d| (d.id.as_str(), d.holder.as_deref()))
    }

    /// The session's clock now, in ms (the host's clock, else pumps).
    #[must_use]
    pub fn now_ms(&self) -> f64 {
        self.clock_now()
    }

    /// How many step commands wait behind the one that runs.
    #[must_use]
    pub fn step_queued(&self) -> usize {
        self.queued.len()
    }

    /// Another editor's step pausing this window, if one is.
    #[must_use]
    pub fn step_pause(&self) -> Option<&craft_live::step::Pause> {
        self.core.paused()
    }

    /// Whether the room takes steps now.
    #[must_use]
    pub fn steps_available(&self) -> bool {
        self.core.steps_available()
    }

    /// The step transitions since the last call (the window's bar and latency marks).
    pub fn take_step_events(&mut self) -> Vec<craft_live::step::StepEvent> {
        self.core.take_step_events()
    }

    /// The page was hidden (`on`) or shown again: a hidden window is not waited for.
    pub fn set_standby(&mut self, on: bool) {
        self.core.set_standby(on);
    }

    /// The page is closing: a pause ends at once; what was kept goes out.
    pub fn closing(&mut self, session: &mut Session) {
        self.core.closing();
        self.flush(session);
    }
}
