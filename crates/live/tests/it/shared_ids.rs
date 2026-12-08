//! A `.pptx` whose slides reuse the same shape ids, as PowerPoint and python-pptx write them
//! (`cNvPr@id` is unique per slide only). The importer keeps file ids per slide, but the room's
//! `shapes` root is keyed by shape id across the deck: the seed must not let one slide's shapes
//! overwrite another's (prod 2026-12-08: every slide but the last showed only its background).
use std::collections::HashSet;
use std::sync::Arc;

use deckcraft_engine::geom::Xfrm;
use deckcraft_model::text::TextBody;
use deckcraft_model::{Animation, Comment, Presentation, Shape, ShapeId, ShapeKind, defaults};

use crate::support::Room;

const SLIDES: usize = 4;

fn boxed(id: u32, text: &str, x: f64) -> Shape {
    Shape {
        id: ShapeId(id),
        name: format!("TextBox {id}"),
        xfrm: Some(Xfrm::new(x, 40.0, 160.0, 60.0)),
        text: Some(TextBody::from_text(text)),
        ..Default::default()
    }
}

/// `SLIDES` slides, each holding shapes 2 and 3 (text "s<i> a", "s<i> b"), a connector 4 glued
/// to them, an animation on 3 triggered by 2 and a comment on 2: the same ids on every slide.
pub fn shared_id_bytes() -> Vec<u8> {
    let mut p = defaults::new_presentation(None);
    let layout = defaults::layout_of_kind(&p, deckcraft_model::LayoutType::Blank).unwrap_or_default();
    p.slides.clear();
    for i in 0..SLIDES {
        let mut s = defaults::new_slide(&mut p, layout).expect("slide");
        let mut cx = Shape { id: ShapeId(4), name: "Connector 4".into(), xfrm: Some(Xfrm::new(200.0, 70.0, 100.0, 0.0)), ..Default::default() };
        cx.kind = ShapeKind::Connector { start: Some((ShapeId(2), 3)), end: Some((ShapeId(3), 1)) };
        cx.geom = deckcraft_model::Geom::preset("straightConnector1");
        s.shapes = vec![boxed(2, &format!("s{i} a"), 40.0), boxed(3, &format!("s{i} b"), 300.0), cx];
        s.animations = vec![Animation { shape: ShapeId(3), trigger: Some(ShapeId(2)), ..Default::default() }];
        s.comments = vec![Comment { author: "A".into(), text: format!("c{i}"), shape: Some(ShapeId(2)), ..Default::default() }];
        p.slides.push(Arc::new(s));
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    // The file really repeats the ids: the plain import keeps them per slide.
    let plain = deckcraft_engine::cmd::file::open_presentation("Deck.pptx", &bytes).expect("open");
    let firsts: Vec<ShapeId> = plain.slides.iter().map(|s| s.shapes.first().map(|x| x.id).unwrap_or_default()).collect();
    assert!(firsts.iter().all(|id| *id == firsts[0]), "fixture: every slide's first shape has the same file id: {firsts:?}");
    bytes
}

fn texts(p: &Presentation, slide: usize) -> Vec<String> {
    p.slides[slide].shapes.iter().filter_map(|s| s.text.as_ref().map(TextBody::text)).collect()
}

#[test]
fn a_deck_reusing_shape_ids_on_each_slide_keeps_every_slides_shapes_live() {
    let bytes = shared_id_bytes();
    let room = Room::with_steps(bytes, 2, 1);
    for (n, peer) in room.peers.iter().enumerate() {
        let shown = peer.doc();
        let rebuilt = peer.rebuilt();
        for i in 0..SLIDES {
            let want = vec![format!("s{i} a"), format!("s{i} b")];
            assert_eq!(texts(&shown, i), want, "peer {n} slide {i}: its own boxes are shown");
            assert_eq!(texts(&rebuilt, i), want, "peer {n} slide {i}: the replica holds its own boxes");
            let s = &shown.slides[i];
            assert_eq!(s.shapes.len(), 3, "peer {n} slide {i}: two boxes and the connector");
            let ids: HashSet<ShapeId> = s.shapes.iter().map(|x| x.id).collect();
            let ShapeKind::Connector { start: Some((a, _)), end: Some((b, _)) } = s.shapes[2].kind else {
                panic!("peer {n} slide {i}: the connector stays glued")
            };
            assert!(ids.contains(&a) && ids.contains(&b), "peer {n} slide {i}: connector ends on its own slide's boxes");
            let anim = s.animations.first().expect("animation kept");
            assert!(ids.contains(&anim.shape) && anim.trigger.is_some_and(|t| ids.contains(&t)), "peer {n} slide {i}: animation follows its shapes");
            assert_eq!(s.shapes[1].id, anim.shape, "peer {n} slide {i}: the animation still targets box b");
            assert!(!s.comments.is_empty(), "peer {n} slide {i}: the comment is kept");
        }
        // Ids are unique across the deck, as the room's `shapes` root needs.
        let mut seen = HashSet::new();
        for s in &shown.slides {
            deckcraft_model::walk(&s.shapes, &mut |sh, _| assert!(seen.insert(sh.id), "peer {n}: shape id {} on two slides", sh.id));
        }
    }
    room.assert_converged();
}

#[test]
fn the_seeded_replica_of_a_deck_reusing_shape_ids_rebuilds_to_the_opened_deck() {
    // Every peer and the worker seed from the same bytes: the renumbering must be the same
    // everywhere, so two independent starts agree on every id.
    let bytes = shared_id_bytes();
    let a = Room::with_steps(bytes.clone(), 1, 3);
    let b = Room::with_steps(bytes, 1, 5);
    assert_eq!(*a.peers[0].doc(), *b.peers[0].doc(), "two rooms on the same bytes open the same deck");
    assert_eq!(*a.peers[0].doc(), a.peers[0].rebuilt(), "the replica rebuilds to the deck shown");
}

/// The renumbering itself, on a deck built in code (a `.pptx` round trip drops a comment's
/// anchor): the first slide keeps its ids, a later clash moves, group children included, and
/// connectors, animations, comments and their replies follow on that slide only.
#[test]
fn unique_shape_ids_moves_later_clashes_and_their_references() {
    let mut p = Presentation::default();
    p.slides.clear();
    for i in 0..2 {
        let inner = boxed(5, "inner", 0.0);
        let group =
            Shape { id: ShapeId(4), kind: ShapeKind::Group { children: vec![inner], child: Xfrm::new(0.0, 0.0, 10.0, 10.0) }, ..Default::default() };
        let mut cx = Shape { id: ShapeId(6), ..Default::default() };
        cx.kind = ShapeKind::Connector { start: Some((ShapeId(2), 0)), end: Some((ShapeId(5), 2)) };
        let reply = Comment { shape: Some(ShapeId(5)), ..Default::default() };
        let s = deckcraft_model::Slide {
            id: deckcraft_model::SlideId(100 + i),
            shapes: vec![boxed(2, "a", 0.0), group, cx],
            animations: vec![Animation { shape: ShapeId(5), trigger: Some(ShapeId(2)), ..Default::default() }],
            comments: vec![Comment { shape: Some(ShapeId(2)), replies: vec![reply], ..Default::default() }],
            ..Default::default()
        };
        p.slides.push(Arc::new(s));
    }
    p.next_id = 200;
    let first = p.slides[0].clone();
    assert!(deckcraft_live::seed::unique_shape_ids(&mut p));
    assert!(Arc::ptr_eq(&p.slides[0], &first), "the first slide keeps its ids and its Arc");
    let s = &p.slides[1];
    let (a, g) = (s.shapes[0].id, s.shapes[1].id);
    let inner = s.shapes[1].children()[0].id;
    assert_eq!([a, g, inner, s.shapes[2].id], [ShapeId(201), ShapeId(202), ShapeId(203), ShapeId(204)], "fresh ids above next_id, in tree order");
    assert_eq!(p.next_id, 204, "next_id stays above every id");
    assert!(matches!(s.shapes[2].kind, ShapeKind::Connector { start: Some((x, 0)), end: Some((y, 2)) } if x == a && y == inner));
    assert_eq!((s.animations[0].shape, s.animations[0].trigger), (inner, Some(a)));
    assert_eq!(s.comments[0].shape, Some(a));
    assert_eq!(s.comments[0].replies[0].shape, Some(inner));
    // Run again: nothing clashes any more, nothing moves.
    let before = p.clone();
    assert!(deckcraft_live::seed::unique_shape_ids(&mut p));
    assert_eq!(p, before, "idempotent");
}
