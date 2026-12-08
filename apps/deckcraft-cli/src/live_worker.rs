//! `deckcraft-cli live-worker`: DeckCraft's document service for live co-editing.
//!
//! The worker loop (the notify endpoint, room tasks, service tickets, checkpoint-then-write saves
//! with `If-Match`, conflict copies on `412`, heartbeats, closing empty rooms) is
//! craft-live-worker's, shared by every Craft app. What is DeckCraft's is here: only `.pptx` files
//! are served (Ruling D13), a room opens from the base the Nextcloud app pinned for the grant, and
//! a checkpoint's state is written back as the file through the engine's own `.pptx` writer, with
//! everything the live schema does not carry (pictures, animations, comments, masters, kept
//! parts) taken from that base.
//!
//! Tickets, tokens and secrets are never logged.

use std::sync::Arc;

use craft_collab::Hub;
use craft_live::{Access, LiveEditing, SERVICE_UID, uid_of};
use craft_live_worker::{DocumentService, LiveDocument};
use deckcraft_engine::Session;
use deckcraft_live::{BaseFile, Deck, DeckLive, deck_from_state};
use deckcraft_model::Slide;

/// DeckCraft's document service: PowerPoint presentations (`.pptx`) only. A file is written back
/// in its own format, and for templates, slide shows or older formats that would lose or change
/// what the file is.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeckService;

/// A presentation open in a live session in the worker: the engine session holding it and the
/// live link over the room. The worker never edits; it only follows the room and saves it.
pub struct DeckWorkerDoc<H: Hub> {
    live: DeckLive<H>,
    session: Session,
    /// The room's document id (`doc:<room>`), for the log; never a ticket.
    room: String,
    /// When the blob store's service ticket was last minted (it lasts 600 s).
    minted: Option<std::time::Instant>,
}

/// The room's blob store (craft_office lane K3) under the Nextcloud URL: the worker fetches the
/// media bytes a step named there before it saves ([`set_blob_store`]).
static BLOB_STORE: std::sync::OnceLock<(String, Arc<craft_live_worker::Secret>)> = std::sync::OnceLock::new();

/// The app's blob route under the Nextcloud URL.
const BLOB_PATH: &str = "/index.php/apps/craft_office/live/blob";

/// Fetch step media from `nextcloud`'s blob store, with service tickets minted with
/// `relay_secret` (as the worker's relay tickets are).
pub fn set_blob_store(nextcloud: &str, relay_secret: Arc<craft_live_worker::Secret>) {
    let _ = BLOB_STORE.set((nextcloud.trim_end_matches('/').to_owned(), relay_secret));
}

fn unix_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// The room id as the app and its blob store know it (no `doc:` prefix).
fn room_id(room: &str) -> &str {
    room.strip_prefix("doc:").unwrap_or(room)
}

impl DocumentService for DeckService {
    type Doc<H: Hub> = DeckWorkerDoc<H>;

    fn accepts(&self, file_name: &str) -> bool {
        is_pptx(file_name)
    }

    /// The replica schema DeckCraft's editors name ([`deckcraft_live::schema`]), so the relay never
    /// lets a worker of another build save a room.
    fn schema(&self) -> &str {
        static SCHEMA: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        SCHEMA.get_or_init(deckcraft_live::schema)
    }

    /// The worker saves exclusive steps: its file is the room's state over the pinned base with
    /// every step's `extras` values ([`deckcraft_live::deck_from_state`]). Whether it announces the
    /// `step` capability is the kill switch's (`--exclusive-steps`, `CRAFT_EXCLUSIVE_STEPS`).
    fn saves_steps(&self) -> bool {
        true
    }

    fn refusal(&self, file_name: &str) -> String {
        format!("only .pptx presentations are edited live, not {file_name}")
    }

    fn open<H: Hub>(&self, hub: H, room: &str, file_name: &str, bytes: &[u8]) -> Result<DeckWorkerDoc<H>, String> {
        // `RoomFiles::base` already checked the pinned base against the hash the app gave.
        let base = BaseFile { bytes, name: file_name, expected_sha256: None };
        let mut session = Session::new();
        let live = DeckLive::start(hub, room, &base, Access::Edit, SERVICE_UID, &mut session).map_err(|e| e.to_string())?;
        let mut doc = DeckWorkerDoc { live, session, room: room.to_owned(), minted: None };
        if let Some((nextcloud, secret)) = BLOB_STORE.get() {
            match craft_live_worker::service_ticket(secret, room_id(room), unix_secs()) {
                Ok(ticket) => {
                    let routes = deckcraft_live::blob::BlobRoutes::new(&format!("{nextcloud}{BLOB_PATH}"), room_id(room), &ticket);
                    doc.set_blob_client(Box::new(deckcraft_live::blob::HttpBlobs::new(routes)));
                    doc.minted = Some(std::time::Instant::now());
                }
                Err(e) => log::warn!("live-worker: no blob store ticket for {room}: {e}"),
            }
        }
        Ok(doc)
    }

    /// Every editor seeds from the base the app pinned when the room opened, so the worker does too:
    /// the file may have been saved since, and a different base would build a different deck.
    fn pinned_base(&self) -> bool {
        true
    }
}

impl<H: Hub> DeckWorkerDoc<H> {
    /// The room's blob store client: K3's routes over HTTP (`open`), or a test's store.
    pub fn set_blob_client(&mut self, client: Box<dyn deckcraft_live::blob::BlobClient>) {
        self.live.set_blob_client(client);
    }

    /// The live presentation's slides as the engine holds them now.
    fn slides(&self) -> Vec<Arc<Slide>> {
        let uid = self.live.doc();
        self.session.documents().iter().find(|d| d.uid == uid).map(|d| d.doc.slides.clone()).unwrap_or_default()
    }
}

impl<H: Hub> LiveDocument<H> for DeckWorkerDoc<H> {
    type Kind = Deck;
    /// The schema shares slides and their shapes, so the slides are what is compared.
    type Snapshot = Vec<Arc<Slide>>;

    fn live(&self) -> &LiveEditing<H, Deck> {
        self.live.core()
    }

    fn live_mut(&mut self) -> &mut LiveEditing<H, Deck> {
        self.live.core_mut()
    }

    fn pump(&mut self) -> usize {
        // The blob store's service ticket, fresh well inside its 600 s.
        if self.minted.is_some_and(|t| t.elapsed() > std::time::Duration::from_secs(300))
            && let Some((_, secret)) = BLOB_STORE.get()
            && let Ok(ticket) = craft_live_worker::service_ticket(secret, room_id(&self.room), unix_secs())
        {
            self.live.renew_blob_ticket(&ticket);
            self.minted = Some(std::time::Instant::now());
        }
        self.live.pump(&mut self.session).iter().filter(|p| uid_of(&p.id) != SERVICE_UID).count()
    }

    fn snapshot(&self) -> Vec<Arc<Slide>> {
        self.slides()
    }

    /// The very same slides, by address: a remote change rebuilds only the slides it touched.
    fn unchanged(&self, a: &Vec<Arc<Slide>>, b: &Vec<Arc<Slide>>) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| Arc::ptr_eq(x, y))
    }

    /// Equal slides: by address first, by value where that differs.
    fn same(&self, a: &Vec<Arc<Slide>>, b: &Vec<Arc<Slide>>) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| Arc::ptr_eq(x, y) || x == y)
    }

    /// The deck the checkpoint's state describes over the base (tombstones removed with the
    /// engine's delete routine, Ruling D7), written as `.pptx`. The written bytes must open again
    /// before they are handed out, so an unreadable file is never written over the last good
    /// one: an error stops the room's saving instead. The state is never compared or hashed: its
    /// bytes are not canonical (L3 M6).
    /// Media a step named in the blob store that this worker has not fetched yet: no file is
    /// written while any is missing (`pump` fetches them).
    fn unresolved_blobs(&self) -> usize {
        self.live.replica().map_or(0, |r| deckcraft_live::extras::unresolved(r.extras()).len())
    }

    fn save(&self, state: &[u8], name: &str) -> Result<Vec<u8>, String> {
        if !is_pptx(name) {
            return Err(DeckService.refusal(name));
        }
        let mut deck = deck_from_state(self.live.base(), state).map_err(|e| e.to_string())?;
        // Shapes added live carry live-minted ids, the room's keys for them for as long as it
        // lives, which the `.pptx` writer would renumber per slide into ids a later slide may
        // hold: give them deck-wide file ids first, the same in every save of the room (whatever
        // changed elsewhere, and after a restart), so the next live session moves no id.
        if !deckcraft_live::seed::file_shape_ids(&mut deck) {
            return Err("the presentation has too many shapes to write".to_owned());
        }
        let bytes = deckcraft_engine::cmd::file::save_bytes(&deck, "pptx").map_err(|e| e.to_string())?;
        deckcraft_engine::cmd::file::open_presentation(name, &bytes).map_err(|e| format!("the written presentation does not open again: {e}"))?;
        log::info!("live-worker: {}: presentation written, state {} bytes, file {} bytes", self.room, state.len(), bytes.len());
        Ok(bytes)
    }
}

/// Whether `name` is a PowerPoint presentation (`.pptx`), the only format edited live.
fn is_pptx(name: &str) -> bool {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    base.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case("pptx"))
}

/// The `--exclusive-steps on|off` flag over `cfg`, whose step settings came from the environment
/// (`CRAFT_EXCLUSIVE_STEPS`). The flag wins when given; without it `cfg` is unchanged. `audit` is
/// `CRAFT_STEP_AUDIT_ROUTE`. A value that is neither `on` nor `off` is refused, so a typo in a
/// kill switch is never read as on.
///
/// # Errors
/// A value other than `on` or `off`.
pub fn with_exclusive_steps_flag(
    cfg: craft_live_worker::Config,
    flag: Option<&str>,
    audit: Option<&str>,
) -> Result<craft_live_worker::Config, String> {
    match flag.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        None => Ok(cfg),
        Some(v @ ("on" | "off")) => cfg.with_steps(Some(v), audit),
        Some(other) => Err(format!("--exclusive-steps must be on or off, got `{other}`")),
    }
}
