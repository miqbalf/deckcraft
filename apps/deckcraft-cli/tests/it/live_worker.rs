//! `live-worker`'s document service against an editor in an in-memory room: the file the worker
//! saves is the presentation the editors see. Decks are built in code through registered
//! commands (rule 24).

// The service is part of the binary; the tests compile the same file.
#[path = "../../src/live_worker.rs"]
pub(crate) mod service;

use std::sync::Arc;

use craft_live::testing::{MemHub, MemRelay, ROOM};
use craft_live::{Access, SERVICE_UID};
use craft_live_worker::{DocumentService, LiveDocument};
use deckcraft_engine::Session;
use deckcraft_engine::cmd::file::{add_opened, open_presentation, save_bytes};
use deckcraft_live::{BaseFile, DeckLive};
use deckcraft_model::{LIVE_ID_BASE, Presentation, Shape, ShapeId, ShapeKind};
use serde_json::{Value, json};
use service::{DeckService, DeckWorkerDoc};

const NAME: &str = "Deck.pptx";

/// 8×8 red PNG.
const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 8, 0, 0, 0, 8, 8, 2, 0, 0, 0, 75, 109, 41, 220, 0, 0, 0, 17, 73, 68, 65,
    84, 120, 156, 99, 184, 163, 161, 129, 21, 49, 12, 45, 9, 0, 123, 123, 75, 1, 251, 162, 81, 240, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn exec(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn id_of(v: &Value) -> ShapeId {
    ShapeId(v.get("id").and_then(Value::as_u64).expect("an id") as u32)
}

/// A box with `text`, named `text`, at `rect`.
fn add_box(s: &mut Session, text: &str, rect: [f64; 4]) -> ShapeId {
    let id = id_of(&exec(s, "shape.insert", json!({"preset": "rect", "rect": rect, "text": text})));
    exec(s, "shape.rename", json!({"id": id.0, "name": text}));
    id
}

/// A deck built with `build` on a new presentation, as `.pptx` bytes.
fn deck_bytes(build: impl FnOnce(&mut Session)) -> Vec<u8> {
    let mut s = Session::with_new();
    build(&mut s);
    save_bytes(&s.active().expect("doc").doc, "pptx").expect("pptx")
}

/// Three slides; the first holds the boxes "alpha", "beta" and "gamma" and the connector "link"
/// from alpha to beta.
fn basic(s: &mut Session) {
    let a = add_box(s, "alpha", [60.0, 60.0, 200.0, 80.0]);
    let b = add_box(s, "beta", [320.0, 60.0, 200.0, 80.0]);
    add_box(s, "gamma", [60.0, 260.0, 200.0, 80.0]);
    let link = id_of(&exec(s, "shape.connect", json!({"from": a.0, "to": b.0})));
    exec(s, "shape.rename", json!({"id": link.0, "name": "link"}));
    exec(s, "slide.new", json!({"layout": "titleAndContent", "title": "Two", "body": "second"}));
    exec(s, "slide.new", json!({"layout": "titleOnly", "title": "Three"}));
    exec(s, "slide.go", json!({"index": 0}));
}

/// One editor and the worker's document service in a room on `bytes`.
struct Rig {
    relay: MemRelay,
    live: DeckLive<MemHub>,
    session: Session,
    doc: DeckWorkerDoc<MemHub>,
}

impl Rig {
    fn new(bytes: &[u8]) -> Rig {
        Rig::on(MemRelay::new(), bytes, &[], &[])
    }

    /// The editor names `steps` and the worker `step` on a relay that keeps the step rules.
    fn stepping(bytes: &[u8]) -> Rig {
        Rig::on(MemRelay::with_steps(), bytes, &["steps"], &["step"])
    }

    fn on(relay: MemRelay, bytes: &[u8], editor: &[&str], worker: &[&str]) -> Rig {
        let hub = relay.connect_with_caps("alice", "Alice", true, editor);
        let mut session = Session::new();
        let base = BaseFile { bytes, name: NAME, expected_sha256: None };
        let live = DeckLive::start(hub, ROOM, &base, Access::Edit, "alice", &mut session).expect("editor starts");
        let worker_hub = relay.connect_with_caps(SERVICE_UID, "Document service", true, worker);
        let doc = DeckService.open(worker_hub, ROOM, NAME, bytes).expect("the service opens the deck");
        let mut rig = Rig { relay, live, session, doc };
        rig.settle();
        assert!(rig.live.editable(), "the editor is live");
        rig
    }

    fn settle(&mut self) {
        for _ in 0..64 {
            self.live.pump(&mut self.session);
            self.doc.pump();
            if self.relay.quiet() && !self.live.holding() {
                self.live.pump(&mut self.session);
                self.doc.pump();
                if self.relay.quiet() {
                    return;
                }
            }
        }
    }

    fn run(&mut self, id: &str, params: Value) -> Value {
        let r = self.live.run(&mut self.session, id, &params).unwrap_or_else(|e| panic!("{id}: {e}"));
        self.settle();
        r
    }

    /// The editor's presentation.
    fn deck(&self) -> Arc<Presentation> {
        let uid = self.live.doc();
        self.session.documents().iter().find(|d| d.uid == uid).expect("the live document").doc.clone()
    }

    fn id(&self, name: &str) -> ShapeId {
        let mut found = None;
        for s in &self.deck().slides {
            deckcraft_model::walk(&s.shapes, &mut |sh, _| {
                if found.is_none() && sh.name == name {
                    found = Some(sh.id);
                }
            });
        }
        found.unwrap_or_else(|| panic!("no shape named {name:?}"))
    }

    /// The worker checkpoints the room and writes the checkpoint as the file.
    fn saved(&mut self) -> Vec<u8> {
        let state = self.doc.live_mut().checkpoint().expect("checkpoint");
        self.settle();
        self.doc.save(&state, NAME).expect("the worker saves")
    }
}

/// Numbers to 1/100 pt: the file stores whole EMUs.
fn rounded(v: Value) -> Value {
    match v {
        Value::Number(n) => n.as_f64().map_or(Value::Number(n), |f| json!((f * 100.0).round() / 100.0)),
        Value::Array(a) => Value::Array(a.into_iter().map(rounded).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, rounded(v))).collect()),
        v => v,
    }
}

/// Each slide in order, and on it each shape in z-order (tree order) with its name, kind, text,
/// geometry, fill and, for a connector, the names of the shapes its ends are glued to. Ids are
/// not compared: the writer renumbers them; slides are compared by order, shapes by name.
fn finger(p: &Presentation) -> Vec<String> {
    let mut out = Vec::new();
    for (i, s) in p.slides.iter().enumerate() {
        out.push(format!("slide {i} hidden={} shapes={}", s.hidden, s.shapes.len()));
        let mut names = std::collections::HashMap::new();
        deckcraft_model::walk(&s.shapes, &mut |sh, _| {
            names.insert(sh.id, sh.name.clone());
        });
        let end = |e: &Option<(ShapeId, u32)>| match e {
            Some((id, site)) => format!("{}#{site}", names.get(id).map_or("?", String::as_str)),
            None => "-".to_owned(),
        };
        deckcraft_model::walk(&s.shapes, &mut |sh: &Shape, depth| {
            let ends = match &sh.kind {
                ShapeKind::Connector { start, end: e } => format!(" ends={}->{}", end(start), end(e)),
                _ => String::new(),
            };
            out.push(format!(
                "  {depth} {:?} {} text={:?} xfrm={} fill={}{ends}",
                sh.name,
                sh.kind_name(),
                sh.text.as_ref().map(|t| t.text()),
                rounded(serde_json::to_value(sh.xfrm).expect("xfrm")),
                serde_json::to_value(&sh.fill).expect("fill"),
            ));
        });
    }
    out
}

fn reopened(bytes: &[u8]) -> Presentation {
    open_presentation(NAME, bytes).expect("the saved file opens")
}

#[test]
fn accepts_only_pptx() {
    assert!(DeckService.accepts("Deck.pptx"));
    assert!(DeckService.accepts("dir/Deck.PPTX"));
    for name in ["Deck.potx", "Deck.ppsx", "Deck.ppt", "Deck.odp", "Deck.deckcraft", "Deck", ".pptx", "Deck.pptx.zip"] {
        assert!(!DeckService.accepts(name), "{name} is not saved live");
    }
    assert!(DeckService.pinned_base(), "rooms open from the base the app pinned");
}

#[test]
fn saved_file_reopens_equal_to_the_live_deck() {
    let mut rig = Rig::new(&deck_bytes(basic));
    let (a, b, g) = (rig.id("alpha"), rig.id("beta"), rig.id("gamma"));
    rig.run("shape.move", json!({"ids": [a.0], "dx": 40.0, "dy": 20.0}));
    rig.run("shape.fill", json!({"ids": [g.0], "color": "#C00000"}));
    rig.run("arrange.sendToBack", json!({"ids": [g.0]}));
    rig.run("edit.delete", json!({"ids": [b.0]}));
    rig.run("text.edit", json!({"id": a.0}));
    rig.run("text.insert", json!({"text": "Z"}));
    rig.run("edit.deselect", json!({}));
    rig.run("slide.move", json!({"from": 2, "to": 0}));

    let want = finger(&rig.deck());
    let joined = want.join("\n");
    assert!(want.iter().any(|l| l.contains("\"gamma\"") && l.contains("\"r\":192")), "the restyle is in the comparison:\n{joined}");
    assert!(joined.contains("Z"), "the typing is in the comparison:\n{joined}");
    assert!(!joined.contains("\"beta\""), "the delete is in the comparison:\n{joined}");
    assert!(joined.contains("ends=alpha#") && joined.contains("->-"), "the connector lost its deleted end:\n{joined}");
    let first = &rig.deck().slides[0];
    assert!(first.shapes.iter().any(|s| s.text.as_ref().is_some_and(|t| t.text() == "Three")), "the third slide moved to the front");

    let saved = rig.saved();
    let got = finger(&reopened(&saved));
    assert_eq!(got, want, "the saved file shows what the editor shows");
}

#[test]
fn saved_connector_between_two_live_minted_shapes_stays_connected() {
    let mut rig = Rig::new(&deck_bytes(basic));
    let left = id_of(&rig.run("shape.insert", json!({"preset": "rect", "rect": [100.0, 380.0, 120.0, 60.0]})));
    rig.run("shape.rename", json!({"id": left.0, "name": "left"}));
    let right = id_of(&rig.run("shape.insert", json!({"preset": "ellipse", "rect": [500.0, 380.0, 120.0, 60.0]})));
    rig.run("shape.rename", json!({"id": right.0, "name": "right"}));
    let joint = id_of(&rig.run("shape.connect", json!({"from": left.0, "to": right.0})));
    rig.run("shape.rename", json!({"id": joint.0, "name": "joint"}));
    for id in [left, right, joint] {
        assert!(id.0 > i32::MAX as u32 && id.0 >= LIVE_ID_BASE, "{:#x} is minted live", id.0);
    }

    let editor = rig.deck();
    let kind = |p: &Presentation| p.slides[0].shapes.iter().find(|s| s.name == "joint").map(|s| s.kind.clone());
    assert!(
        matches!(kind(&editor), Some(ShapeKind::Connector { start: Some(_), end: Some(_) })),
        "the editor holds the connector: {:?}",
        kind(&editor)
    );
    let rebuilt = deckcraft_live::deck_from_doc(rig.live.base(), rig.live.replica().expect("replica"));
    assert!(
        matches!(kind(&rebuilt), Some(ShapeKind::Connector { start: Some(_), end: Some(_) })),
        "the room holds the connector: {:?}",
        kind(&rebuilt)
    );
    let saved = reopened(&rig.saved());
    let slide = &saved.slides[0];
    let named = |name: &str| slide.shapes.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{name} is saved"));
    let ShapeKind::Connector { start: Some((from, _)), end: Some((to, _)) } = named("joint").kind else {
        panic!("the connector keeps both ends: {:?}", named("joint").kind)
    };
    assert_eq!((from, to), (named("left").id, named("right").id), "its ends name the two shapes");
    assert_eq!(finger(&saved), finger(&rig.deck()), "and the rest of the file is the editor's");
}

#[test]
fn save_keeps_pictures_and_unshared_parts_from_the_base() {
    let bytes = deck_bytes(|s| {
        basic(s);
        exec(s, "insert.picture", json!({"data": deckcraft_engine::cmd::base64_encode(PNG), "name": "red.png", "rect": [600.0, 300.0, 80.0, 80.0]}));
        let g = add_box(s, "anim", [400.0, 400.0, 100.0, 50.0]);
        exec(s, "animation.add", json!({"effect": "fade", "ids": [g.0]}));
        exec(s, "comment.add", json!({"text": "keep this comment"}));
    });
    let base = reopened(&bytes);
    let pictures = |p: &Presentation| -> Vec<Vec<u8>> {
        let mut v: Vec<Vec<u8>> = p.media.iter().map(|m| m.data.to_vec()).collect();
        v.sort();
        v
    };
    let parts = |p: &Presentation| {
        let s = &p.slides[0];
        (
            s.shapes.iter().filter(|sh| matches!(sh.kind, ShapeKind::Picture { .. })).count(),
            s.animations.len(),
            s.comments.iter().map(|c| c.text.clone()).collect::<Vec<_>>(),
        )
    };
    assert!(pictures(&base).iter().any(|d| d == PNG), "the base holds the picture");
    let (pics, anims, comments) = parts(&base);
    assert!(pics == 1 && anims == 1 && comments == ["keep this comment"], "the base holds the parts: {:?}", parts(&base));

    let mut rig = Rig::new(&bytes);
    let a = rig.id("alpha");
    rig.run("text.edit", json!({"id": a.0}));
    rig.run("text.insert", json!({"text": "Q"}));
    rig.run("edit.deselect", json!({}));
    let saved = reopened(&rig.saved());
    assert_eq!(pictures(&saved), pictures(&base), "the picture's bytes are saved");
    assert_eq!(parts(&saved), parts(&base), "the picture, the animation and the comment are saved");
    assert_eq!(finger(&saved), finger(&rig.deck()), "with the editor's typing");
    assert!(finger(&saved).join("\n").contains("Q"), "the typing is in the comparison");
}

#[test]
fn an_unchanged_room_saves_nothing() {
    let mut rig = Rig::new(&deck_bytes(basic));
    let before = rig.doc.snapshot();
    rig.settle();
    let idle = rig.doc.snapshot();
    assert!(rig.doc.unchanged(&before, &idle), "pumping an idle room replaces no slide");
    assert!(rig.doc.same(&before, &idle));
    let a = rig.id("alpha");
    rig.run("shape.move", json!({"ids": [a.0], "dx": 10.0}));
    let after = rig.doc.snapshot();
    assert!(!rig.doc.unchanged(&before, &after), "an edit replaces a slide");
    assert!(!rig.doc.same(&before, &after), "and the content differs");
}

/// D2 review Minor 5: a deck holding live-minted ids, kept as a native file (a recovered copy),
/// reopens without a live session and still grows below the live range.
#[test]
fn a_recovered_native_deck_with_live_ids_still_grows() {
    let mut rig = Rig::new(&deck_bytes(basic));
    let live_id = id_of(&rig.run("shape.insert", json!({"preset": "rect", "rect": [100.0, 380.0, 120.0, 60.0]})));
    assert!(live_id.0 >= LIVE_ID_BASE);
    let native = save_bytes(&rig.deck(), "deckcraft").expect("native");
    let deck = open_presentation("Recovered.deckcraft", &native).expect("reopens");
    assert!(deck.next_id < LIVE_ID_BASE, "the counter stays below the live range");
    let mut s = Session::new();
    add_opened(&mut s, "Recovered.deckcraft", None, deck);
    let mut ids = std::collections::HashSet::new();
    for s in &s.active().expect("doc").doc.slides {
        deckcraft_model::walk(&s.shapes, &mut |sh, _| {
            ids.insert(sh.id);
        });
    }
    assert!(ids.contains(&live_id), "the live-minted shape is kept");
    for _ in 0..3 {
        let id = id_of(&exec(&mut s, "shape.insert", json!({"preset": "rect", "rect": [10.0, 10.0, 40.0, 40.0]})));
        assert!(id.0 < LIVE_ID_BASE, "a new id {:#x} is below the live range", id.0);
        assert!(ids.insert(id), "and unused");
    }
}

/// A worker whose replica fell behind for good (another client's updates wait on one that never
/// reaches the room) ends its link as Broken, the status on which craft-live-worker stops saving,
/// tells the editors to reopen and leaves the file at its last good save. Nothing after the break
/// is taken in: the worker's slides stay those of that save.
#[test]
fn a_worker_that_fell_behind_for_good_reports_broken() {
    use craft_collab::{CRDT_TEXT, ClientMsg, Hub, Replica, TextPayload};
    use craft_live::LiveStatus;
    use deckcraft_live::DeckDoc;

    let mut rig = Rig::new(&deck_bytes(basic));
    let a = rig.id("alpha");
    rig.run("shape.move", json!({"ids": [a.0], "dx": 10.0}));
    let good = rig.doc.snapshot();
    let mut rogue = DeckDoc::from_state(&rig.live.replica().expect("replica").state()).expect("state");
    rogue.set_client(30_000).expect("space");
    let mut write = |s: String| {
        rogue.write(false, |t| {
            t.set_shape(a, "name", json!(s));
            Ok(())
        })
    };
    let _lost = write("first".into()).expect("first");
    let later: Vec<Vec<u8>> = (0..4).map(|i| write(format!("{i}").repeat(400 * 1024)).expect("later")).collect();
    let mut hub = rig.relay.connect("rogue", "Rogue", true);
    for (i, u) in later.iter().enumerate() {
        let params = serde_json::to_value(TextPayload::new(u)).expect("payload");
        hub.send(ClientMsg::Submit { doc: ROOM.into(), local: i as u64 + 1, command: CRDT_TEXT.into(), params, scope: None, fence: None })
            .expect("send");
    }
    for _ in 0..4 {
        rig.live.pump(&mut rig.session);
        rig.doc.pump();
    }
    assert!(matches!(rig.doc.live().status(), LiveStatus::Broken(_)), "the worker's link ended: {:?}", rig.doc.live().status());
    assert!(rig.doc.same(&good, &rig.doc.snapshot()), "the worker holds the last good deck");
}

/// Steps the editor took (a slide size, an animation, a picture) are in the file the worker saves.
#[test]
fn the_saved_file_keeps_exclusive_steps() {
    let bytes = deck_bytes(basic);
    let mut rig = Rig::stepping(&bytes);
    assert!(rig.live.steps_available(), "the room takes steps with this worker");
    let alpha = rig.id("alpha");
    let size = rig.deck().slide_size;
    for (id, params) in [
        ("design.slideSize", json!({"preset": "standard"})),
        ("animation.add", json!({"effect": "fade", "ids": [alpha.0]})),
        ("insert.picture", json!({"data": deckcraft_engine::cmd::base64_encode(PNG), "name": "red.png"})),
    ] {
        rig.live.run(&mut rig.session, id, &params).unwrap_or_else(|e| panic!("{id}: {e}"));
        for _ in 0..8 {
            rig.settle();
        }
    }
    let file = reopened(&rig.saved());
    assert!(file.slide_size != size, "the size step is saved");
    assert!(!file.slides[0].animations.is_empty(), "the animation step is saved");
    assert!(file.media.iter().any(|m| *m.data == PNG), "the picture's bytes are saved");
}

/// A comment that mentions someone, made live as a step, is in the file the worker writes with
/// its id and mention, and reads back as `@label` text.
#[test]
fn the_saved_file_keeps_a_comment_with_its_mentions() {
    let mut rig = Rig::stepping(&deck_bytes(basic));
    let id = "{3F2504E0-4F89-41D3-9A0C-0305E82C3301}";
    let ada = json!({"kind": "user", "id": "ada", "label": "Ada Lovelace"});
    rig.live.run(&mut rig.session, "comment.add", &json!({"text": "@Ada Lovelace look", "commentId": id, "mentions": [ada]})).expect("asked");
    for _ in 0..8 {
        rig.settle();
    }
    let file = reopened(&rig.saved());
    let c = &file.slides[0].comments;
    assert_eq!(c.len(), 1, "{c:?}");
    assert!(c[0].id == id && c[0].text.contains("@Ada Lovelace"), "{c:?}");
    assert_eq!(c[0].mentions.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["ada"]);
}

#[test]
fn the_worker_names_the_editors_schema_and_takes_the_steps_switch() {
    assert!(DeckService.schema() == deckcraft_live::schema(), "the editors' schema");
    assert!(DeckService.saves_steps());
    let cfg = || {
        let (relay, worker) = ("a7Qz9Lm2Xc4Vb8Nn1Ks6Dd3Ff5Gg0Hh7Jj", "p2Wq8Er4Ty6Ui1Op3As5Df7Gh9Jk0Lz2Xc");
        craft_live_worker::Config::new("127.0.0.1:9557", "http://relay.test", "http://cloud.test", true, Some(relay), Some(worker))
            .unwrap_or_else(|e| panic!("config: {e}"))
    };
    assert!(service::with_exclusive_steps_flag(cfg(), Some("off"), None).is_ok());
    assert!(service::with_exclusive_steps_flag(cfg(), Some("of"), None).is_err(), "a typo is refused, never read as on");
}

/// With a blob store configured, a room whose steps named no stored bytes has nothing to fetch:
/// the worker saves at once.
#[test]
fn a_room_without_stored_media_has_nothing_unresolved() {
    let secret = craft_live_worker::Secret::new("CRAFT_RELAY_SECRET", Some("a7Qz9Lm2Xc4Vb8Nn1Ks6Dd3Ff5Gg0Hh7Jj")).expect("secret");
    service::set_blob_store("http://cloud.test", Arc::new(secret));
    let mut rig = Rig::stepping(&deck_bytes(basic));
    rig.settle();
    assert!(rig.doc.unresolved_blobs() == 0);
    assert!(!rig.saved().is_empty());
}

/// Review N1: the worker holds a room's stored media only while the room is open.
#[test]
fn a_closed_room_frees_the_media_the_worker_fetched() {
    let mut rig = Rig::stepping(&deck_bytes(basic));
    let store = deckcraft_live::blob::MemBlobs::new();
    rig.live.set_blob_client(Box::new(store.client()));
    rig.doc.set_blob_client(Box::new(store.client()));
    // A noisy 600x200 PNG, over the inline size, built here.
    let png = noisy_png(600, 200);
    let sha = deckcraft_live::blob::sha256_hex(&png);
    rig.live.run(&mut rig.session, "insert.picture", &json!({"data": deckcraft_engine::cmd::base64_encode(&png), "name": "n.png"})).expect("picture");
    for _ in 0..8 {
        rig.settle();
    }
    assert!(reopened(&rig.saved()).media.iter().any(|m| *m.data == png), "the worker saves the stored bytes");
    let Rig { live, session, doc, relay: _ } = rig;
    drop((live, session));
    assert!(deckcraft_live::blob::known(&sha).is_some(), "the worker's room still holds them");
    drop(doc);
    assert!(deckcraft_live::blob::known(&sha).is_none(), "freed with the worker's room");
}

fn noisy_png(w: u32, h: u32) -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for b in data {
            c ^= u32::from(*b);
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    let mut x = 7u32;
    let mut noise = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as u8
    };
    let raw: Vec<u8> = (0..h).flat_map(|_| std::iter::once(0u8).chain((0..w * 3).map(|_| noise()).collect::<Vec<_>>())).collect();
    let mut z = vec![0x78, 0x01];
    let n = raw.chunks(65535).count();
    for (i, chunk) in raw.chunks(65535).enumerate() {
        z.push(u8::from(i + 1 == n));
        let len = chunk.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for v in &raw {
        a = (a + u32::from(*v)) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc(&c).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

/// Each named shape of `p` with its slide index and id.
fn named_ids(p: &Presentation) -> std::collections::BTreeMap<String, (usize, u32)> {
    let mut out = std::collections::BTreeMap::new();
    for (i, s) in p.slides.iter().enumerate() {
        deckcraft_model::walk(&s.shapes, &mut |sh, _| {
            out.insert(sh.name.clone(), (i, sh.id.0));
        });
    }
    out
}

/// A box named `name` on slide `slide`, added by the editor (a live-minted id).
fn add_named(rig: &mut Rig, slide: usize, name: &str) -> ShapeId {
    rig.run("slide.go", json!({"index": slide}));
    let id = id_of(&rig.run("shape.insert", json!({"preset": "rect", "rect": [400.0, 300.0, 120.0, 60.0], "text": name})));
    rig.run("shape.rename", json!({"id": id.0, "name": name}));
    assert!(id.0 >= LIVE_ID_BASE, "{name} is minted live");
    id
}

/// The room keys a live-added shape by its live-minted id for as long as the room lives (every
/// editor holds that key), so the file's id for it is the worker's to give, and it must be the
/// same in every save of the room: adds, deletes and slide moves elsewhere, or a worker that
/// restarted on the room, must not move it (udinpc 2026-12-09: a restart showed the room's ids,
/// and each save could renumber the file's).
#[test]
fn live_added_shapes_keep_their_file_ids_in_every_save_of_the_room() {
    let bytes = deck_bytes(basic);
    let mut rig = Rig::new(&bytes);
    add_named(&mut rig, 1, "gone");
    add_named(&mut rig, 1, "late1");
    add_named(&mut rig, 2, "late2");
    add_named(&mut rig, 2, "late3");
    let first = named_ids(&reopened(&rig.saved()));
    for name in ["gone", "late1", "late2", "late3"] {
        assert!(first[name].1 < LIVE_ID_BASE, "{name} has a file id: {first:?}");
    }

    // Edits before them in deck order: an add on the first slide, a delete, a slide move.
    add_named(&mut rig, 0, "early");
    let gone = rig.id("gone");
    rig.run("edit.delete", json!({"ids": [gone.0]}));
    rig.run("slide.move", json!({"from": 2, "to": 0}));
    let saved = reopened(&rig.saved());
    let second = named_ids(&saved);
    assert_eq!(finger(&saved), finger(&rig.deck()), "the file is the editor's deck");
    for name in ["late1", "late2", "late3"] {
        assert_eq!(second[name].1, first[name].1, "{name} keeps its file id: {first:?} then {second:?}");
    }

    // The worker restarts on the same room (its history, not a new seed): the same ids again.
    let hub = rig.relay.connect_with_caps(SERVICE_UID, "Document service", true, &[]);
    rig.doc = DeckService.open(hub, ROOM, NAME, &bytes).expect("the restarted service opens the room");
    rig.settle();
    let third = named_ids(&reopened(&rig.saved()));
    assert_eq!(third, second, "a restarted worker writes the same ids");
    assert!(rig.id("late1").0 >= LIVE_ID_BASE, "the room still keys late1 by its live-minted id");
}

/// The part `name` of the package `bytes`, as text.
fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip package");
    let mut s = String::new();
    std::io::Read::read_to_string(&mut z.by_name(name).unwrap_or_else(|_| panic!("{name} in the package")), &mut s).expect("read");
    s
}

/// The `id` of every `<tag ` element of `xml`, in order.
fn element_ids(xml: &str, tag: &str) -> Vec<u64> {
    xml.match_indices(&format!("<{tag} "))
        .map(|(at, _)| {
            let rest = &xml[at..];
            let rest = &rest[..rest.find('>').expect("element end")];
            let v = rest.split(" id=\"").nth(1).expect("an id").split('"').next().expect("id value");
            v.parse().unwrap_or_else(|_| panic!("{tag} id {v:?}"))
        })
        .collect()
}

/// The slide, master and layout ids of the saved file `bytes`: every `sldId` is 256 + its
/// position (256..2^31 as the schema wants), every `sldMasterId`/`sldLayoutId` is unique and at
/// or above 2^31 (below 2^32). Returns the `presentation.xml` id lists.
fn checked_part_ids(bytes: &[u8], slides: usize) -> (Vec<u64>, Vec<u64>) {
    let pres = part(bytes, "ppt/presentation.xml");
    let sld = element_ids(&pres, "p:sldId");
    assert_eq!(sld, (256..256 + slides as u64).collect::<Vec<_>>(), "sldId is 256 + position");
    let mut big = element_ids(&pres, "p:sldMasterId");
    let masters = big.len();
    let z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip package");
    let names: Vec<String> = z.file_names().filter(|n| n.starts_with("ppt/slideMasters/") && n.ends_with(".xml")).map(String::from).collect();
    for name in names {
        big.extend(element_ids(&part(bytes, &name), "p:sldLayoutId"));
    }
    assert!(masters > 0 && big.len() > masters, "masters and layouts are listed: {big:?}");
    assert!(big.iter().all(|id| (1u64 << 31..1u64 << 32).contains(id)), "master and layout ids in 2^31..2^32: {big:?}");
    assert_eq!(big.iter().collect::<std::collections::HashSet<_>>().len(), big.len(), "unique: {big:?}");
    (sld, big)
}

/// Slides added live carry live-minted ids, as their shapes do, but no model slide, master or
/// layout id reaches the file: the writer numbers `sldId` by position (256 + index, so always
/// valid, unique and in slide order) and masters and layouts from 2^31 on, and the reader gives
/// every slide a fresh id. So a live-added or duplicated slide has a valid file id, the same in
/// every save of the room and after a worker restart, and one that follows a move or a delete as
/// every save of DeckCraft does (the file names a slide by its place, never by the room's key).
#[test]
fn live_added_slides_get_valid_positional_file_ids_in_every_save() {
    let bytes = deck_bytes(basic);
    let mut rig = Rig::new(&bytes);
    rig.run("slide.go", json!({"index": 0}));
    rig.run("slide.new", json!({"layout": "titleOnly", "title": "Live A"}));
    rig.run("slide.duplicate", json!({"index": 2}));
    add_named(&mut rig, 1, "on live A");
    let live = rig.deck().slides.iter().filter(|s| s.id.0 >= LIVE_ID_BASE).count();
    assert_eq!(live, 2, "the new and the duplicated slide are minted live");

    let first = rig.saved();
    let (_, layouts) = checked_part_ids(&first, 5);
    let reopened_first = reopened(&first);
    assert_eq!(finger(&reopened_first), finger(&rig.deck()), "the file is the editor's deck");
    assert!(reopened_first.slides.iter().all(|s| s.id.0 < LIVE_ID_BASE), "no live slide id in the reopened file");

    // A worker restart on the same room writes the same ids.
    let hub = rig.relay.connect_with_caps(SERVICE_UID, "Document service", true, &[]);
    rig.doc = DeckService.open(hub, ROOM, NAME, &bytes).expect("the restarted service opens the room");
    rig.settle();
    let second = rig.saved();
    assert_eq!(part(&second, "ppt/presentation.xml"), part(&first, "ppt/presentation.xml"), "a restart writes the same ids");
    assert_eq!(named_ids(&reopened(&second)), named_ids(&reopened_first));

    // Moves, a delete and another add: still 256 + position, the same masters and layouts.
    rig.run("slide.move", json!({"from": 1, "to": 4}));
    rig.run("slide.delete", json!({"index": 0}));
    rig.run("slide.go", json!({"index": 2}));
    rig.run("slide.new", json!({"layout": "blank"}));
    let third = rig.saved();
    let (_, layouts3) = checked_part_ids(&third, 5);
    assert_eq!(layouts3, layouts, "master and layout ids do not move");
    assert_eq!(finger(&reopened(&third)), finger(&rig.deck()), "the slides are in the editor's order");
}
