//! Exclusive steps (lane D1): every command the room does not share as it goes runs as a step,
//! and the other editors, a late joiner and the saver end with the same deck.

use craft_live::Access;
use craft_live::testing::MemRelay;
use deckcraft_live::step::OLD_PEER_TEXT;
use deckcraft_live::{NOT_YET_TEXT, deck_from_state};
use deckcraft_model::Presentation;
use serde_json::json;

use crate::support::{Room, add_box, basic, deck_bytes, find};

/// Pump until the room is quiet and every step is over.
fn settle(r: &mut Room) {
    for _ in 0..8 {
        r.settle();
        if r.peers.iter().all(|p| p.live.step_waiting().is_none() && p.live.step_pause().is_none()) {
            break;
        }
        r.tick(500);
    }
    r.settle();
}

/// What the saver writes: the file with the room's state over it.
fn saved(r: &Room) -> Presentation {
    let p = r.peers.last().expect("saver");
    let state = craft_collab::Replica::state(p.live.replica().expect("replica"));
    deck_from_state(p.live.base(), &state).expect("rebuild")
}

/// Every peer shows the same deck, the replicas rebuild to it, and the saver's file holds it.
fn converged(r: &Room) {
    r.assert_converged();
    let first = r.peers[0].doc();
    assert!(saved(r) == *first, "the saver's deck is the shared one");
}

#[test]
fn a_slide_size_change_is_a_step_while_another_editor_types() {
    let mut r = Room::with_steps(basic(), 2, 1);
    assert!(r.peers[0].live.steps_available(), "the room takes steps");
    assert!(r.peers[0].live.allows("design.slideSize").is_ok(), "nothing is greyed");
    let size = r.peers[1].doc().slide_size;
    let beta = find(&r.peers[1].doc(), "beta");
    r.peers[1].session.execute("edit.select", &json!({"ids": [beta.0]})).expect("select");
    r.peers[0].run("design.slideSize", json!({"preset": "standard"})).expect("asked");
    r.peers[1].run("shape.fill", json!({"ids": [beta.0], "color": "#C00000"})).expect("fill");
    settle(&mut r);
    converged(&r);
    let p = r.peers[1].doc();
    assert!(p.slide_size != size, "the new size reached the other editor");
    assert!(!r.peers[1].live.replica().expect("replica").extras().is_empty(), "the size travels as an extras value");
    assert!(r.peers[0].notices.is_empty(), "no failure: {:?}", r.peers[0].notices);
}

#[test]
fn a_late_joiner_sees_the_step() {
    let bytes = basic();
    let mut r = Room::with_steps(bytes.clone(), 2, 2);
    r.peers[0].run("design.slideSize", json!({"preset": "standard"})).expect("asked");
    settle(&mut r);
    let i = r.join_with(&bytes, &["steps"]);
    settle(&mut r);
    assert!(r.peers[i].doc().slide_size == r.peers[0].doc().slide_size, "the joiner has the step");
    converged(&r);
}

#[test]
fn undo_and_redo_of_a_step_are_steps() {
    let mut r = Room::with_steps(basic(), 2, 3);
    let size = r.peers[0].doc().slide_size;
    r.peers[0].run("design.slideSize", json!({"preset": "standard"})).expect("asked");
    settle(&mut r);
    assert!(r.peers[0].doc().slide_size != size, "resized");
    assert!(r.peers[0].live.is_step("edit.undo"), "undo of a step is a step");
    r.peers[0].run("edit.undo", json!({})).expect("undo");
    settle(&mut r);
    converged(&r);
    assert!(r.peers[1].doc().slide_size == size, "the undo reached the other editor");
    r.peers[0].run("edit.redo", json!({})).expect("redo");
    settle(&mut r);
    converged(&r);
    assert!(r.peers[1].doc().slide_size != size, "the redo reached the other editor");
}

#[test]
fn two_editors_asking_at_once_both_land_in_turn() {
    let mut r = Room::with_steps(basic(), 2, 4);
    r.peers[0].run("design.slideSize", json!({"preset": "standard"})).expect("asked");
    r.peers[1].run("file.properties", json!({"title": "Shared deck"})).expect("asked");
    settle(&mut r);
    converged(&r);
    let p = r.peers[0].doc();
    assert!(p.props.title == "Shared deck", "the second step landed: {:?}", p.props.title);
    assert!(p.slide_size.width < 960.0, "the first one too");
}

#[test]
fn an_animated_slide_is_copied_as_a_step() {
    let bytes = deck_bytes(|s| {
        add_box(s, "moving", [60.0, 60.0, 200.0, 80.0]);
        let id = find(&s.active().expect("doc").doc, "moving");
        s.execute("edit.select", &json!({"ids": [id.0]})).expect("select");
        s.execute("animation.add", &json!({"effect": "fade"})).expect("animate");
    });
    let mut r = Room::with_steps(bytes, 2, 5);
    r.peers[0].run("slide.duplicate", json!({"index": 0})).expect("duplicate");
    settle(&mut r);
    converged(&r);
    let p = r.peers[1].doc();
    assert!(p.slides.len() == 2 && p.slides.iter().all(|s| !s.animations.is_empty()), "the copy keeps its animation");
}

#[test]
fn animations_and_a_table_are_steps() {
    let mut r = Room::with_steps(basic(), 2, 6);
    let alpha = find(&r.peers[0].doc(), "alpha");
    r.peers[0].session.execute("edit.select", &json!({"ids": [alpha.0]})).expect("select");
    r.peers[0].run("animation.add", json!({"effect": "fade"})).expect("animate");
    settle(&mut r);
    r.peers[1].run("insert.table", json!({"rows": 2, "cols": 3})).expect("table");
    settle(&mut r);
    converged(&r);
    let p = r.peers[0].doc();
    assert!(!p.slides[0].animations.is_empty(), "the animation is shared");
    assert!(p.slides.iter().any(|s| s.shapes.iter().any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Table(_)))), "the table is shared");
}

#[test]
fn a_picture_is_a_step_and_its_bytes_reach_everyone() {
    let mut r = Room::with_steps(basic(), 2, 7);
    // A 1x1 GIF.
    let gif = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
    r.peers[0].run("insert.picture", json!({"data": gif, "name": "dot.gif"})).expect("picture");
    settle(&mut r);
    converged(&r);
    let p = r.peers[1].doc();
    assert!(p.media.len() > r.peers[1].live.base().media.len(), "the picture's bytes are in the other editor's deck");
}

#[test]
fn without_steps_in_the_room_the_commands_read_as_before() {
    // No saver: the room takes no steps.
    let mut r = Room::on(MemRelay::with_steps(), basic(), &[Access::Edit, Access::Edit], &["steps"], false, 8);
    assert!(!r.peers[0].live.steps_available());
    assert!(r.peers[0].run("design.slideSize", json!({"preset": "standard"})) == Err(NOT_YET_TEXT.to_owned()));
}

#[test]
fn an_older_editor_in_the_room_pauses_steps_with_its_reason() {
    let bytes = basic();
    let mut r = Room::with_steps(bytes.clone(), 1, 9);
    // An editor of a build before steps names no `steps` capability.
    let old = r.join_with(&bytes, &[]);
    settle(&mut r);
    let got = r.peers[0].run("design.slideSize", json!({"preset": "standard"}));
    assert!(got == Err(OLD_PEER_TEXT.to_owned()), "{got:?}");
    assert!(r.peers[old].live.editable(), "the older editor still edits");
}

/// Every picture shape's media item is in the deck.
fn dangling(p: &Presentation) -> usize {
    let mut n = 0;
    for s in &p.slides {
        deckcraft_model::walk(&s.shapes, &mut |sh, _| {
            if let deckcraft_model::ShapeKind::Picture { fill } = &sh.kind
                && !p.media.iter().any(|m| m.id == fill.media)
            {
                n += 1;
            }
        });
    }
    n
}

const GIF: &str = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

#[test]
fn undo_of_a_picture_keeps_the_bytes_a_peers_copy_uses() {
    // Review C1: Ann inserts a picture, Bob duplicates the slide, Ann undoes her picture.
    let mut r = Room::with_steps(basic(), 2, 21);
    r.peers[0].run("insert.picture", json!({"data": GIF, "name": "dot.gif"})).expect("picture");
    settle(&mut r);
    r.peers[1].run("slide.duplicate", json!({"index": 0})).expect("duplicate");
    settle(&mut r);
    r.peers[0].run("edit.undo", json!({})).expect("undo");
    settle(&mut r);
    converged(&r);
    for (i, p) in r.peers.iter().enumerate() {
        assert!(dangling(&p.doc()) == 0, "peer {i}: no picture points at missing bytes");
    }
    assert!(dangling(&saved(&r)) == 0, "the saver's file keeps the bytes");
    assert!(dangling(&r.peers[0].doc()) == 0 && r.peers[0].doc().slides.len() == 4, "Bob's copy stays");
}

#[test]
fn undo_of_a_step_whose_key_someone_changed_since_is_refused_whole() {
    // Review I1: Ann changes the theme, Bob renames a layout of the same master, Ann undoes.
    let mut r = Room::with_steps(basic(), 2, 22);
    r.peers[0].run("design.theme", json!({"name": "Harbor"})).expect("theme");
    settle(&mut r);
    r.peers[1].run("master.renameLayout", json!({"name": "Renamed"})).expect("rename");
    settle(&mut r);
    let before = r.peers[0].doc();
    r.peers[0].notices.clear();
    let _ = r.peers[0].run("edit.undo", json!({}));
    settle(&mut r);
    converged(&r);
    assert!(deckcraft_live::extras::deck_differs(&r.peers[0].doc(), &before).is_none(), "nothing of the step was undone");
    let want = deckcraft_live::step::undo_conflict_text(deckcraft_live::step::WHAT_DESIGN);
    assert!(r.peers[0].notices.iter().any(|n| n.text == want), "told why: {:?}", r.peers[0].notices);
}

#[test]
fn undo_that_would_remove_a_layout_in_use_is_refused() {
    let mut r = Room::with_steps(basic(), 2, 23);
    r.peers[0].run("master.insertLayout", json!({"name": "Fresh"})).expect("layout");
    settle(&mut r);
    r.peers[1].run("slide.layout", json!({"layout": "Fresh", "index": 1})).expect("use it");
    settle(&mut r);
    let used = r.peers[1].doc().slides[1].layout;
    let _ = r.peers[0].run("edit.undo", json!({}));
    settle(&mut r);
    converged(&r);
    let p = r.peers[0].doc();
    assert!(p.masters.iter().any(|m| m.layouts.iter().any(|l| l.id == used)), "the layout Bob's slide is on stays");
}

#[test]
fn a_step_commands_own_error_is_told() {
    // Review I2: the command runs at a later pump; its error must still reach the person.
    let mut r = Room::with_steps(basic(), 2, 24);
    let got = r.peers[0].run("insert.video", json!({"data": "bm90IGEgdmlkZW8=", "name": "clip.mp4"}));
    settle(&mut r);
    let told = got.is_err() || !r.peers[0].notices.is_empty();
    assert!(told, "the error is told: {got:?} {:?}", r.peers[0].notices);
    converged(&r);
}

#[test]
fn a_waiting_step_acts_on_what_was_selected_when_it_was_given() {
    // Review I3: Ann's step waits behind Bob's; meanwhile she selects another shape.
    let mut r = Room::with_steps(basic(), 2, 25);
    let (alpha, beta) = (find(&r.peers[0].doc(), "alpha"), find(&r.peers[0].doc(), "beta"));
    r.peers[1].run("file.properties", json!({"title": "Bob first"})).expect("bob");
    r.peers[0].session.execute("edit.select", &json!({"ids": [alpha.0]})).expect("select");
    r.peers[0].run("animation.add", json!({"effect": "fade"})).expect("asked");
    r.peers[0].session.execute("edit.select", &json!({"ids": [beta.0]})).expect("select beta");
    settle(&mut r);
    converged(&r);
    let anims: Vec<_> = r.peers[1].doc().slides[0].animations.iter().map(|a| a.shape).collect();
    assert!(anims == vec![alpha], "the animation is on alpha, as given: {anims:?}");
}

#[test]
fn undo_pressed_while_a_step_waits_runs_after_it() {
    let mut r = Room::with_steps(basic(), 2, 26);
    let size = r.peers[0].doc().slide_size;
    r.peers[1].run("file.properties", json!({"title": "Bob first"})).expect("bob");
    r.peers[0].run("design.slideSize", json!({"preset": "standard"})).expect("asked");
    let _ = r.peers[0].run("edit.undo", json!({}));
    settle(&mut r);
    converged(&r);
    assert!(r.peers[1].doc().slide_size == size, "the undo took back the size step, after it ran");
}

#[test]
fn a_kept_target_that_is_gone_is_refused_with_a_reason() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 10.0, 10.0], "text": "x"})).expect("box");
    let doc = s.active().expect("doc").uid;
    let t = deckcraft_live::step::Target::capture(&s, doc);
    s.execute("edit.delete", &json!({})).expect("delete");
    assert!(t.restore(&mut s, doc) == Err(deckcraft_live::step::TARGET_GONE_TEXT));
}

/// Review I5: how long 40 remote edits take to land on a peer after a 2.4 MB picture step.
#[test]
#[ignore = "a timing probe; run by hand"]
fn probe_remote_landing_with_a_live_picture() {
    let mut r = Room::with_steps(basic(), 2, 27);
    let png = deckcraft_engine::cmd::base64_encode(&big_png(900, 900));
    r.peers[0].run("insert.picture", json!({"data": png, "name": "big.png"})).expect("picture");
    settle(&mut r);
    assert!(r.peers[1].doc().media.iter().any(|m| m.data.len() > 2_000_000), "the picture landed");
    let alpha = find(&r.peers[0].doc(), "alpha");
    let t = std::time::Instant::now();
    for i in 0..40 {
        r.peers[0].run("shape.fill", json!({"ids": [alpha.0], "color": format!("#{:02X}0000", i * 5)})).expect("fill");
        r.pump(0);
        r.pump(1);
    }
    eprintln!("probe: 40 remote landings took {} ms", t.elapsed().as_millis());
}

/// A `w`×`h` RGB PNG of noise, stored uncompressed (about 3 bytes a pixel), built here.
fn big_png(w: u32, h: u32) -> Vec<u8> {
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
    // Each row: filter byte 0, then noise.
    let mut x = 1u32;
    let mut noise = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as u8
    };
    let raw: Vec<u8> = (0..h).flat_map(|_| std::iter::once(0u8).chain((0..w * 3).map(|_| noise()).collect::<Vec<_>>())).collect();
    let mut z = vec![0x78, 0x01];
    for (i, chunk) in raw.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= raw.len();
        z.push(u8::from(last));
        let n = chunk.len() as u16;
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&(!n).to_le_bytes());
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

#[test]
fn large_media_go_through_the_blob_store_and_every_peer_fetches_them() {
    // Review I6: bytes over the inline size are put in the room's store before the step, and the
    // step names them; the other windows and the saver fetch them back.
    let mut r = Room::with_steps(basic(), 2, 28);
    let store = deckcraft_live::blob::MemBlobs::new();
    for p in &mut r.peers {
        p.live.set_blob_client(Box::new(store.client()));
    }
    let png = big_png(400, 400);
    let sha = deckcraft_live::blob::sha256_hex(&png);
    r.peers[0].run("insert.picture", json!({"data": deckcraft_engine::cmd::base64_encode(&png), "name": "big.png"})).expect("picture");
    settle(&mut r);
    assert!(store.contains(&sha), "the bytes are in the room's store");
    let value = r.peers[1]
        .live
        .replica()
        .expect("replica")
        .extras()
        .iter()
        .find(|(k, _)| k.starts_with("media/") && !k.ends_with("_order"))
        .map(|(_, v)| v.clone());
    let value = value.expect("a media value");
    assert!(value.get("blob").is_some() && value.get("data").is_none(), "the step names the bytes, not carries them: {}", value.to_string().len());
    // As if the other windows were other processes: they fetch the bytes back.
    deckcraft_live::blob::forget(&sha);
    for _ in 0..4 {
        settle(&mut r);
    }
    assert!(store.counts().1 > 0, "fetched from the store");
    converged(&r);
    assert!(r.peers[1].doc().media.iter().any(|m| *m.data == png), "the other editor has the bytes");
    assert!(saved(&r).media.iter().any(|m| *m.data == png), "the saver's file has them");
}

#[test]
fn a_closed_room_releases_its_media_bytes() {
    // Review N1: bytes are held by the rooms that read them, and go with the last one.
    let mut r = Room::with_steps(basic(), 2, 29);
    let store = deckcraft_live::blob::MemBlobs::new();
    for p in &mut r.peers {
        p.live.set_blob_client(Box::new(store.client()));
    }
    let png = big_png(300, 301);
    let sha = deckcraft_live::blob::sha256_hex(&png);
    r.peers[0].run("insert.picture", json!({"data": deckcraft_engine::cmd::base64_encode(&png), "name": "held.png"})).expect("picture");
    settle(&mut r);
    assert!(deckcraft_live::blob::known(&sha).is_some(), "held while the room is open");
    drop(r);
    assert!(deckcraft_live::blob::known(&sha).is_none(), "freed when the room closed");
}

#[test]
fn revert_and_accepting_compared_changes_say_why_they_are_not_taken_live() {
    let mut r = Room::with_steps(basic(), 2, 30);
    let before = r.peers[0].doc();
    for (id, why) in [("file.revert", deckcraft_live::gate::REVERT_LIVE_TEXT), ("review.accept", deckcraft_live::gate::ACCEPT_LIVE_TEXT)] {
        assert!(r.peers[0].live.allows(id) == Err(why), "{id} is not offered, with its reason");
        assert!(r.peers[0].run(id, json!({"all": true})) == Err(why.to_owned()), "{id} is refused");
    }
    assert!(std::sync::Arc::ptr_eq(&before, &r.peers[0].doc()), "the deck is untouched");
}

#[test]
fn a_step_given_during_a_drag_that_holds_a_remote_change_runs_after_the_drop() {
    // Review M6: the held change no longer makes the step fail with the generic text.
    use crate::support::ev;
    use deckcraft_engine::PointerKind;
    let mut r = Room::with_steps(basic(), 2, 31);
    let beta = find(&r.peers[0].doc(), "beta");
    r.peers[0].session.pointer(ev(PointerKind::Down, 160.0, 100.0)).expect("down");
    r.peers[0].session.pointer(ev(PointerKind::Drag, 200.0, 120.0)).expect("drag");
    r.peers[1].run("shape.fill", json!({"ids": [beta.0], "color": "#00A000"})).expect("fill");
    for _ in 0..4 {
        r.pump_all();
    }
    assert!(r.peers[0].live.holding(), "the fill waits for the drop");
    r.peers[0].notices.clear();
    let got = r.peers[0].run("file.properties", json!({"title": "During a drag"}));
    for _ in 0..4 {
        r.pump_all();
    }
    r.peers[0].session.pointer(ev(PointerKind::Up, 220.0, 130.0)).expect("up");
    settle(&mut r);
    converged(&r);
    assert!(got.is_ok(), "{got:?}");
    assert!(!r.peers[0].notices.iter().any(|n| n.text == deckcraft_live::step::STEP_FAILED_TEXT), "{:?}", r.peers[0].notices);
    assert!(r.peers[1].doc().props.title == "During a drag", "the step ran after the drop");
}

/// A comment that mentions someone is a step: its id and mentions travel with it to the other
/// editors and the saver, and it is not in the room before the step is over (the window posts
/// the mention only then).
#[test]
fn a_comment_with_mentions_is_a_step_that_carries_them() {
    let mut r = Room::with_steps(basic(), 2, 7);
    let id = "{3F2504E0-4F89-41D3-9A0C-0305E82C3301}";
    let ada = json!({"kind": "user", "id": "ada", "label": "Ada Lovelace"});
    r.peers[0].run("comment.add", json!({"text": "@Ada Lovelace look here", "commentId": id, "mentions": [ada]})).expect("asked");
    assert!(r.peers[0].live.step_waiting().is_some(), "the comment waits for the room");
    assert!(r.peers[1].doc().slides[0].comments.is_empty(), "not shared before the step");
    settle(&mut r);
    converged(&r);
    assert!(r.peers[0].live.step_waiting().is_none(), "the step is over");
    for p in [r.peers[1].doc(), std::sync::Arc::new(saved(&r))] {
        let c = &p.slides[0].comments;
        assert_eq!(c.len(), 1, "{c:?}");
        assert_eq!(c[0].id, id);
        assert_eq!(c[0].mentions.len(), 1);
        assert_eq!(c[0].mentions[0].id, "ada");
    }
    // A reply that mentions someone else carries its own id and mention too.
    let bob = json!({"kind": "email", "id": "bob@example.org", "label": "bob@example.org"});
    r.peers[1].run("comment.reply", json!({"index": 0, "text": "cc @bob@example.org", "mentions": [bob]})).expect("asked");
    settle(&mut r);
    converged(&r);
    let reply = &r.peers[0].doc().slides[0].comments[0].replies[0];
    assert!(deckcraft_model::is_comment_guid(&reply.id) && reply.mentions[0].id == "bob@example.org", "{reply:?}");
}

/// The relay's copy of a `deckcraft/4` room (collab-craft `Shadow`: typed roots, step content in
/// `extras`) takes a room whose comment steps carry ids and mentions, whole and as the step's
/// op: the new fields live inside the comments value's JSON text, which the relay does not read.
#[test]
fn the_relay_copy_of_a_revision_4_room_takes_comments_with_mentions() {
    let mut r = Room::with_steps(basic(), 2, 9);
    let mentions: Vec<serde_json::Value> =
        (0..12).map(|i| json!({"kind": "email", "id": format!("p{i}@example.org"), "label": format!("p{i}@example.org")})).collect();
    let text = (0..12).map(|i| format!("@p{i}@example.org")).collect::<Vec<_>>().join(" ");
    r.peers[0].run("comment.add", json!({"text": text, "mentions": mentions})).expect("asked");
    settle(&mut r);
    converged(&r);
    assert_eq!(r.peers[1].doc().slides[0].comments[0].mentions.len(), 12, "all twelve travel with the comment");
    let state = craft_collab::Replica::state(r.peers[0].live.replica().expect("replica"));
    for schema in ["deckcraft/4_d1mn1", deckcraft_live::schema().as_str()] {
        let mut whole = craft_collab::shadow::Shadow::new(Some(schema));
        assert_eq!(whole.admit_state(&state), Ok(()), "{schema}: the checkpoint");
        assert!(whole.holds_step_content(), "{schema}: the comments are step content");
        let mut op = craft_collab::shadow::Shadow::new(Some(schema));
        assert_eq!(op.admit_op(&state, true), Ok(()), "{schema}: as a step's op");
    }
}
