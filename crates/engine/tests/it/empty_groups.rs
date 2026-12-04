//! A delete takes away only the groups it empties: a group the deck already held empty stays,
//! however much else on the slide is deleted (D0 round 2; the live rebuild runs every delete
//! through the same routine, so this is shared live too).

use std::sync::Arc;

use deckcraft_engine::Session;
use deckcraft_engine::delete_shapes_in;
use deckcraft_engine::model::{Presentation, Shape, ShapeId};
use serde_json::json;

fn insert(s: &mut Session, x: f64) -> ShapeId {
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 100.0, 80.0, 60.0]})).expect("insert");
    ShapeId(r["id"].as_u64().expect("an id").try_into().expect("an id fits"))
}

fn ids(p: &Presentation) -> Vec<ShapeId> {
    let mut out = Vec::new();
    deckcraft_engine::model::walk(&p.slides[0].shapes, &mut |s, _| out.push(s.id));
    out
}

#[test]
fn a_delete_removes_only_the_groups_it_empties() {
    let mut s = Session::with_new();
    let a = insert(&mut s, 40.0);
    let b = insert(&mut s, 160.0);
    let c = insert(&mut s, 280.0);
    s.execute("arrange.group", &json!({"ids": [b.0, c.0]})).expect("group");
    let mut p: Presentation = (*s.active().expect("a document").doc).clone();
    let group: Shape = p.slides[0].shapes.iter().find(|x| x.is_group()).cloned().expect("the group");
    // A group the deck holds empty (a file can carry one).
    let mut empty = group.clone();
    empty.id = ShapeId(9_999);
    empty.children_mut().expect("a group").clear();
    Arc::make_mut(&mut p.slides[0]).shapes.push(empty);

    let gone = delete_shapes_in(&mut p, 0, &[a]);
    assert_eq!(gone, vec![a], "deleting a loose shape takes nothing else");
    assert!(ids(&p).contains(&ShapeId(9_999)), "the empty group stays");

    let gone = delete_shapes_in(&mut p, 0, &[b]);
    assert_eq!(gone, vec![b], "the group keeps its other child");
    assert!(ids(&p).contains(&group.id) && ids(&p).contains(&ShapeId(9_999)));

    let mut gone = delete_shapes_in(&mut p, 0, &[c]);
    gone.sort();
    let mut want = vec![group.id, c];
    want.sort();
    assert_eq!(gone, want, "the group this delete emptied goes with its last child");
    assert!(!ids(&p).contains(&group.id), "the emptied group is gone");
    assert!(ids(&p).contains(&ShapeId(9_999)), "the group that was empty before stays");
}
