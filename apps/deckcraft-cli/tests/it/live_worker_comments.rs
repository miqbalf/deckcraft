//! Slide comments in a live room are saved by the worker on its own (owner, 2026-12-16: "a comment
//! is not saved if we don't save manually"). Every comment command runs as an exclusive step whose
//! change lies only in the room's `extras` (the slide's `comments`), never in the shapes. The real
//! worker loop ([`Room::step`]) on a relay with the step rules, a fake Nextcloud and a clock the
//! test moves: after each change nobody saves, and the file Nextcloud holds must still get the
//! change within the worker's quiet period plus a margin.

// The worker's document service, compiled once for the whole test binary by `live_worker.rs`.
use crate::live_worker::service;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use craft_live::testing::{MemHub, MemRelay};
use craft_live::{Access, SERVICE_UID};
use craft_live_worker::{Clock, Flow, Nextcloud, QUIET_MS, Room, RoomFiles, Secret};
use deckcraft_engine::Session;
use deckcraft_engine::cmd::file::{open_presentation, save_bytes};
use deckcraft_live::{BaseFile, DeckLive};
use deckcraft_model::Comment;
use serde_json::{Value, json};
use service::DeckService;
use sha2::Digest;

const NAME: &str = "Deck.pptx";
const NC_ROOM: &str = "dev:42:9";
const TOKEN: &str = "grantTokenAbc123";
const PREFIX: &str = "/index.php/apps/craft_office/api/v1";

#[derive(Default)]
struct NcState {
    file: Vec<u8>,
    etag: String,
    base: Vec<u8>,
    puts: usize,
}

type Nc = Arc<Mutex<NcState>>;

fn reply(status: StatusCode, headers: &[(&'static str, String)], body: Vec<u8>) -> Response {
    let mut r = (status, body).into_response();
    for (k, v) in headers {
        if let Ok(v) = HeaderValue::from_str(v) {
            r.headers_mut().insert(*k, v);
        }
    }
    r
}

async fn get_file(State(st): State<Nc>, Path(_room): Path<String>) -> Response {
    let s = st.lock().unwrap();
    reply(StatusCode::OK, &[("ETag", format!("\"{}\"", s.etag)), ("Content-Disposition", format!("attachment; filename=\"{NAME}\""))], s.file.clone())
}

async fn put_file(State(st): State<Nc>, headers: HeaderMap, Path(_room): Path<String>, body: Bytes) -> Response {
    let if_match = headers.get("If-Match").and_then(|v| v.to_str().ok()).unwrap_or("").trim_matches('"').to_owned();
    let mut s = st.lock().unwrap();
    if if_match != s.etag {
        return reply(StatusCode::PRECONDITION_FAILED, &[], Vec::new());
    }
    s.puts += 1;
    s.file = body.to_vec();
    s.etag = format!("etag-after-{}", s.puts);
    reply(StatusCode::OK, &[("Content-Type", "application/json".into())], json!({ "etag": s.etag }).to_string().into_bytes())
}

async fn get_base(State(st): State<Nc>, Path(_room): Path<String>) -> Response {
    let b = st.lock().unwrap().base.clone();
    let sha: String = sha2::Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect();
    reply(StatusCode::OK, &[("X-Craft-Base-Sha256", sha)], b)
}

async fn ok(Path(_room): Path<(String, String)>) -> Response {
    reply(StatusCode::OK, &[], Vec::new())
}

async fn fake_nextcloud(file: Vec<u8>) -> (String, Nc) {
    let st: Nc = Arc::new(Mutex::new(NcState { base: file.clone(), file, etag: "etag-0".into(), puts: 0 }));
    let app = Router::new()
        .route(&format!("{PREFIX}/file/{{room}}"), get(get_file).put(put_file))
        .route(&format!("{PREFIX}/base/{{room}}"), get(get_base))
        .route(&format!("{PREFIX}/room/{{room}}/{{what}}"), post(ok))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), st)
}

struct TestClock(AtomicU64);

impl Clock for TestClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn unix_ms(&self) -> i64 {
        1_795_269_780_000 + i64::try_from(self.now_ms()).unwrap()
    }
}

struct World {
    nc: Nc,
    clock: Arc<TestClock>,
    room: Room<MemHub, DeckService>,
    session: Session,
    live: DeckLive<MemHub>,
}

/// A deck of two slides, each with a title, built through registered commands.
fn deck() -> Vec<u8> {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "titleOnly", "title": "One"})).expect("slide");
    s.execute("slide.new", &json!({"layout": "titleOnly", "title": "Two"})).expect("slide");
    s.execute("slide.go", &json!({"index": 0})).expect("go");
    save_bytes(&s.active().expect("doc").doc, "pptx").expect("pptx")
}

/// The comments the file holds on its first slide.
fn comments_in(bytes: &[u8]) -> Vec<Comment> {
    open_presentation(NAME, bytes).expect("the saved file opens").slides[0].comments.clone()
}

impl World {
    async fn new(bytes: Vec<u8>) -> World {
        let (base, nc) = fake_nextcloud(bytes.clone()).await;
        let secret = Secret::new("CRAFT_WORKER_SECRET", Some(&"w".repeat(64))).expect("secret");
        let client = Nextcloud::new(&base, Arc::new(secret)).expect("client");
        let (tx, rx) = tokio::sync::watch::channel(TOKEN.to_owned());
        std::mem::forget(tx);
        let files = RoomFiles::new(Arc::new(client), NC_ROOM.to_owned(), rx);
        let relay = MemRelay::with_steps();
        let clock = Arc::new(TestClock(AtomicU64::new(0)));
        let c = clock.clone();
        relay.set_clock(move || c.now_ms() as f64);
        let hub = relay.connect_with_caps(SERVICE_UID, "Document service", true, &["step"]);
        let room = Room::open_with(Arc::new(DeckService), hub, files, clock.clone()).await.expect("room opens");
        let mut session = Session::new();
        let hub = relay.connect_with_caps("alice", "Alice", true, &["steps"]);
        let b = BaseFile { bytes: &bytes, name: NAME, expected_sha256: None };
        let mut live = DeckLive::start(hub, &format!("doc:{NC_ROOM}"), &b, Access::Edit, "alice", &mut session).expect("editor starts");
        let c = clock.clone();
        live.set_clock(Box::new(move || c.now_ms() as f64));
        let mut w = World { nc, clock, room, session, live };
        for _ in 0..10 {
            w.tick(200).await;
        }
        assert!(w.live.editable(), "the editor is live");
        w
    }

    async fn tick(&mut self, ms: u64) {
        self.clock.0.fetch_add(ms, Ordering::SeqCst);
        self.live.pump(&mut self.session);
        assert_eq!(self.room.step().await, Flow::Continue, "the room stays open");
        self.live.pump(&mut self.session);
    }

    /// Run `id` as the editor and let its step go through (never a manual save).
    async fn run(&mut self, id: &str, params: Value) {
        self.live.run(&mut self.session, id, &params).unwrap_or_else(|e| panic!("{id}: {e}"));
        for _ in 0..20 {
            self.tick(50).await;
            if !self.live.holding() {
                break;
            }
        }
    }

    /// Wait up to the quiet period plus 20 s for a new write; the file Nextcloud holds then.
    async fn saved_after(&mut self, puts_before: usize, what: &str) -> Vec<u8> {
        let mut waited = 0;
        while waited < QUIET_MS + 20_000 {
            self.tick(1_000).await;
            waited += 1_000;
            if self.nc.lock().unwrap().puts > puts_before {
                self.tick(1_000).await;
                return self.nc.lock().unwrap().file.clone();
            }
        }
        panic!("{what}: the worker never saved the change on its own (no write in {} s)", waited / 1000);
    }

    fn puts(&self) -> usize {
        self.nc.lock().unwrap().puts
    }
}

#[tokio::test]
async fn every_slide_comment_change_is_saved_without_a_manual_save() {
    let mut w = World::new(deck()).await;
    w.session.execute("slide.go", &json!({"index": 0})).expect("go");

    let p = w.puts();
    w.run("comment.add", json!({"text": "first note", "x": 40.0, "y": 40.0})).await;
    let saved = w.saved_after(p, "new comment").await;
    let c = comments_in(&saved);
    assert!(c.iter().any(|c| c.text.contains("first note")), "new comment in the file: {c:?}");

    let p = w.puts();
    w.run("comment.reply", json!({"index": 0, "text": "a reply"})).await;
    let saved = w.saved_after(p, "reply").await;
    let c = comments_in(&saved);
    assert!(c.iter().any(|c| c.replies.iter().any(|r| r.text.contains("a reply"))), "reply in the file: {c:?}");

    let p = w.puts();
    w.run("comment.resolve", json!({"index": 0, "resolved": true})).await;
    let saved = w.saved_after(p, "resolve").await;
    let c = comments_in(&saved);
    assert!(c.iter().any(|c| c.text.contains("first note") && c.resolved), "resolved in the file: {c:?}");

    let p = w.puts();
    w.run("comment.delete", json!({"index": 0})).await;
    let saved = w.saved_after(p, "delete").await;
    let c = comments_in(&saved);
    assert!(c.iter().all(|c| !c.text.contains("first note")), "deleted in the file: {c:?}");
}
