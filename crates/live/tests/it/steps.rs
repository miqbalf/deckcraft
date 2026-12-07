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
