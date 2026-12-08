//! Review of the per-slide shape id fix (dadd5bfb): live adds on renumbered slides, the saved
//! file, a reopen, and the seed's own guard.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_collab::Replica;
use deckcraft_live::{DeckDoc, DeckSeed, deck_from_doc};
use deckcraft_model::text::TextBody;
use deckcraft_model::{Presentation, Shape, ShapeId, Slide, SlideId};
use serde_json::json;

use crate::shared_ids::shared_id_bytes;
use crate::support::Room;

fn all_unique(p: &Presentation) -> Result<(), String> {
    let mut seen = HashSet::new();
    for (i, s) in p.slides.iter().enumerate() {
        let mut bad = None;
        deckcraft_model::walk(&s.shapes, &mut |sh, _| {
            if !seen.insert(sh.id) {
                bad = Some(sh.id);
            }
        });
        if let Some(id) = bad {
            return Err(format!("shape id {} again on slide {i}", id.0));
        }
    }
    Ok(())
}

fn texts(p: &Presentation, slide: usize) -> Vec<String> {
    let mut out = vec![];
    deckcraft_model::walk(&p.slides[slide].shapes, &mut |sh, _| {
        if let Some(t) = &sh.text {
            out.push(t.text());
        }
    });
    out.sort();
    out
}

fn ids_by_slide(p: &Presentation) -> Vec<Vec<u32>> {
    p.slides
        .iter()
        .map(|s| {
            let mut v = vec![];
            deckcraft_model::walk(&s.shapes, &mut |sh, _| v.push(sh.id.0));
            v
        })
        .collect()
}

fn add_on(room: &mut Room, peer: usize, slide: usize, text: &str) {
    room.peers[peer].run("slide.go", json!({"index": slide})).expect("go");
    room.peers[peer].run("shape.insert", json!({"preset": "rect", "rect": [400.0, 300.0, 120.0, 60.0], "text": text})).expect("insert");
}

/// Two peers add shapes at once on the same renumbered slide and on others: every add lands on
/// its slide, ids stay unique deck-wide, the room converges.
#[test]
fn concurrent_adds_on_renumbered_slides_converge() {
    for seed in [1u64, 2, 3, 7] {
        let mut room = Room::new(shared_id_bytes(), 2, seed);
        room.settle();
        add_on(&mut room, 0, 1, "p0 on 1");
        add_on(&mut room, 1, 1, "p1 on 1");
        add_on(&mut room, 1, 3, "p1 on 3");
        add_on(&mut room, 0, 2, "p0 on 2");
        room.settle();
        room.assert_converged();
        let d = room.peers[0].doc();
        all_unique(&d).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        assert_eq!(texts(&d, 1), vec!["p0 on 1", "p1 on 1", "s1 a", "s1 b"], "seed {seed}");
        assert_eq!(texts(&d, 2), vec!["p0 on 2", "s2 a", "s2 b"], "seed {seed}");
        assert_eq!(texts(&d, 3), vec!["p1 on 3", "s3 a", "s3 b"], "seed {seed}");
    }
}

/// What the document service writes for `room` (`live_worker::save`): the replica over the
/// base, live-minted ids given their file ids, as `.pptx`.
fn saved(room: &Room) -> Vec<u8> {
    let p = &room.peers[0];
    let mut deck = deck_from_doc(p.live.base(), p.live.replica().expect("replica"));
    assert!(deckcraft_live::seed::file_shape_ids(&mut deck));
    deckcraft_engine::cmd::file::save_bytes(&deck, "pptx").expect("save")
}

/// Shapes whose id the live seed moves when `bytes` is opened again.
fn moved_on_reopen(bytes: &[u8]) -> (Presentation, usize) {
    let plain = deckcraft_engine::cmd::file::open_presentation("Deck.pptx", bytes).expect("open");
    let mut re = plain.clone();
    assert!(deckcraft_live::seed::unique_shape_ids(&mut re));
    let moved = ids_by_slide(&plain).iter().flatten().zip(ids_by_slide(&re).iter().flatten()).filter(|(a, b)| a != b).count();
    (plain, moved)
}

/// The saved file keeps every slide's shapes, valid per-slide ids and slide 0's original ids,
/// and a reopen is stable: the next live session does not move ids again.
#[test]
fn a_save_after_live_adds_reopens_without_moving_ids() {
    let bytes = shared_id_bytes();
    let orig = deckcraft_engine::cmd::file::open_presentation("Deck.pptx", &bytes).expect("open");
    let mut room = Room::with_steps(bytes, 1, 5);
    room.settle();
    for i in 0..4 {
        add_on(&mut room, 0, i, &format!("new {i}"));
    }
    room.settle();
    let first = saved(&room);
    let (plain, moved) = moved_on_reopen(&first);
    for i in 0..4 {
        assert_eq!(texts(&plain, i), {
            let mut v = vec![format!("new {i}"), format!("s{i} a"), format!("s{i} b")];
            v.sort();
            v
        });
        let ids = ids_by_slide(&plain)[i].clone();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len(), "slide {i}: valid per-slide ids");
    }
    assert_eq!(ids_by_slide(&plain)[0][..3], ids_by_slide(&orig)[0][..3], "slide 0 keeps its file ids");
    eprintln!("ids after first save: {:?}", ids_by_slide(&plain));
    assert_eq!(moved, 0, "a reopen of the saved file moves no id (no drift): {:?}", ids_by_slide(&plain));
    // A second session without edits writes the same ids again.
    let room2 = Room::with_steps(first.clone(), 1, 9);
    let second = saved(&room2);
    let (plain2, _) = moved_on_reopen(&second);
    assert_eq!(ids_by_slide(&plain2), ids_by_slide(&plain), "a session without edits keeps every id");
}

/// The seed itself must never let one entry overwrite another: a deck that reaches it with a
/// shape id on two slides (any caller but `DeckLive::start`) is refused, not seeded short.
#[test]
fn the_seed_refuses_a_shape_id_on_two_slides() {
    let mut p = Presentation::default();
    p.slides.clear();
    for i in 0..2u32 {
        let sh = Shape { id: ShapeId(2), text: Some(TextBody::from_text(&format!("t{i}"))), ..Default::default() };
        p.slides.push(Arc::new(Slide { id: SlideId(100 + i), shapes: vec![sh], ..Default::default() }));
    }
    let seed = DeckSeed { base_sha256: [1; 32], deck: Arc::new(p.clone()) };
    match DeckDoc::seeded(&seed) {
        Err(_) => {}
        Ok(doc) => {
            let back = deck_from_doc(&p, &doc);
            let n: HashMap<usize, usize> = back.slides.iter().enumerate().map(|(i, s)| (i, s.shapes.len())).collect();
            panic!("seeded short without an error: shapes per slide {n:?}");
        }
    }
}

/// The file id of each text's shape in the saved `bytes`.
fn file_ids(bytes: &[u8]) -> HashMap<String, u32> {
    let plain = deckcraft_engine::cmd::file::open_presentation("Deck.pptx", bytes).expect("open");
    all_unique(&plain).expect("deck-wide ids");
    let mut out = HashMap::new();
    for s in &plain.slides {
        deckcraft_model::walk(&s.shapes, &mut |sh, _| {
            if let Some(t) = &sh.text {
                out.insert(t.text(), sh.id.0);
            }
        });
    }
    out
}

/// Two editors add shapes at once, before and after a save: the room keeps every shape's
/// live-minted key, and the file id a save gave a live-added shape stays its id in the next save,
/// whichever peer (id space) adds later and on whichever slide.
#[test]
fn concurrent_adds_keep_earlier_file_ids_across_saves() {
    for seed in [1u64, 2, 3, 7] {
        let mut room = Room::new(shared_id_bytes(), 2, seed);
        room.settle();
        add_on(&mut room, 1, 3, "p1 on 3");
        add_on(&mut room, 0, 2, "p0 on 2");
        room.settle();
        let first = file_ids(&saved(&room));
        add_on(&mut room, 0, 0, "p0 on 0");
        add_on(&mut room, 1, 1, "p1 on 1");
        add_on(&mut room, 0, 2, "p0 on 2 again");
        room.settle();
        room.assert_converged();
        let second = file_ids(&saved(&room));
        for t in ["p1 on 3", "p0 on 2"] {
            assert_eq!(second[t], first[t], "seed {seed}: {t} keeps its file id: {first:?} then {second:?}");
        }
        assert_eq!(saved(&room), saved(&room), "seed {seed}: the same room writes the same file");
    }
}

/// A base counter so high that a space's stretch would reach `i32::MAX` (the writer's limit):
/// those live-minted ids take the lowest free ids above the counter instead, still unique, below
/// the limit, and with the slide's connector ends following.
#[test]
fn file_ids_near_the_top_fall_back_to_free_ids() {
    use deckcraft_model::{LIVE_ID_BASE, ShapeKind};
    let mut p = Presentation::default();
    p.slides.clear();
    let top = i32::MAX as u32 - 70_000;
    p.next_id = top;
    let a = ShapeId(LIVE_ID_BASE | 1 << 16 | 3);
    let b = ShapeId(LIVE_ID_BASE | 9 << 16);
    let mut link = Shape { id: ShapeId(LIVE_ID_BASE | 9 << 16 | 1), ..Default::default() };
    link.kind = ShapeKind::Connector { start: Some((a, 0)), end: Some((b, 2)) };
    let shapes =
        vec![Shape { id: ShapeId(top), ..Default::default() }, Shape { id: a, ..Default::default() }, Shape { id: b, ..Default::default() }, link];
    p.slides.push(Arc::new(Slide { id: SlideId(256), shapes, ..Default::default() }));
    assert!(deckcraft_live::seed::file_shape_ids(&mut p));
    let ids = ids_by_slide(&p)[0].clone();
    assert_eq!(ids, vec![top, top + 4, top + 1, top + 2], "space 1 keeps its stretch; space 9 takes free ids");
    let ShapeKind::Connector { start: Some((s, 0)), end: Some((e, 2)) } = p.slides[0].shapes[3].kind else { panic!("connector") };
    assert_eq!((s.0, e.0), (top + 4, top + 1), "the connector's ends follow");
}
