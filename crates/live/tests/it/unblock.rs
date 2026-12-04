//! Lane D0: commands that were refused live but only touch what the room shares. Each one is
//! shared between two peers that end equal, and the shared deck saved as `.pptx` reads back with
//! the change.

use std::collections::BTreeSet;

use deckcraft_live::sections::consistent;
use deckcraft_live::{MEDIA_TEXT, SECTIONS_TEXT};
use deckcraft_model::{Presentation, Section, Shape, ShapeId, ShapeKind, SlideId};
use serde_json::json;

use crate::support::{Rng, Room, add_box, basic, deck_bytes, find, seeds_or, shape_of};

/// A 1×1 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// The shared deck saved as `.pptx` and opened again.
fn saved(p: &Presentation) -> Presentation {
    let bytes = deckcraft_pptx::export(p).expect("save");
    deckcraft_pptx::import(&bytes).expect("open")
}

/// Every shape of `p` with its parent, in walk order.
fn all_shapes(p: &Presentation) -> Vec<(ShapeId, Shape)> {
    let mut out = Vec::new();
    for s in &p.slides {
        deckcraft_model::walk(&s.shapes, &mut |sh, _| out.push((sh.id, sh.clone())));
    }
    out
}

fn texts(p: &Presentation) -> Vec<String> {
    let mut v: Vec<String> = all_shapes(p).into_iter().filter_map(|(_, s)| s.text.map(|t| t.text())).filter(|t| !t.is_empty()).collect();
    v.sort();
    v
}

fn texts_of(shapes: &[Shape]) -> String {
    let mut out = Vec::new();
    deckcraft_model::walk(shapes, &mut |sh, _| out.extend(sh.text.as_ref().map(|t| t.text())));
    out.join("|")
}

fn groups(p: &Presentation) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for s in &p.slides {
        deckcraft_model::walk(&s.shapes, &mut |sh, _| {
            if let ShapeKind::Group { children, .. } = &sh.kind {
                let mut t: Vec<String> = children.iter().filter_map(|c| c.text.as_ref().map(|t| t.text())).collect();
                t.sort();
                out.push(t);
            }
        });
    }
    out
}

fn pictures(p: &Presentation) -> Vec<Shape> {
    all_shapes(p).into_iter().map(|(_, s)| s).filter(|s| matches!(s.kind, ShapeKind::Picture { .. })).collect()
}

fn picture_deck() -> Vec<u8> {
    deck_bytes(|s| {
        add_box(s, "caption", [60.0, 300.0, 200.0, 60.0]);
        s.execute("insert.picture", &json!({"data": PNG, "name": "dot.png", "rect": [60.0, 60.0, 160.0, 160.0]})).expect("picture");
        s.execute("slide.new", &json!({"layout": "titleOnly", "title": "Two"})).expect("slide");
        s.execute("slide.go", &json!({"index": 0})).expect("go");
    })
}

// ---- Speaker notes: the body properties are shared (the audit's contradiction) ----

fn body_again() -> serde_json::Value {
    json!({
        "body": {"insetL": 18.0, "insetT": 9.0, "wrap": true},
        "paragraphs": [{"runs": [{"text": "Say hello first"}]}]
    })
}

#[test]
fn notes_with_new_body_properties_are_shared_and_saved() {
    let mut r = Room::new(basic(), 2, 101);
    r.peers[0].run("slide.notes", json!({"index": 0, "body": body_again()})).expect("the notes change is shared, not refused");
    r.settle();
    r.assert_converged();
    for (i, p) in r.peers.iter().enumerate() {
        let notes = &p.doc().slides[0].notes;
        assert!(notes.text() == "Say hello first", "peer {i} has the notes text");
        assert!(notes.body.inset_l == Some(18.0) && notes.body.inset_t == Some(9.0), "peer {i} has the notes' body properties");
    }
    let back = saved(&r.peers[1].rebuilt());
    assert!(back.slides[0].notes.text() == "Say hello first", "the saved file has the notes");
    // What a save by one person keeps of the notes' body, a save of the shared deck keeps too.
    let mut alone = deckcraft_engine::Session::new();
    let data = deckcraft_engine::cmd::base64_encode(&basic());
    alone.execute("file.openBytes", &json!({"name": "a.pptx", "data": data})).expect("open");
    alone.execute("slide.notes", &json!({"index": 0, "body": body_again()})).expect("notes");
    let single = saved(&alone.active().expect("doc").doc);
    assert!(
        back.slides[0].notes.body == single.slides[0].notes.body,
        "the saved notes' body is what a single-user save keeps: {:?} against {:?}",
        back.slides[0].notes.body,
        single.slides[0].notes.body
    );
}

#[test]
fn notes_body_and_notes_typing_at_once_keep_both() {
    for seed in 1..4 {
        let mut r = Room::new(basic(), 2, 110 + seed);
        r.peers[1].run("slide.notes", json!({"index": 0, "text": "Typed"})).expect("type");
        r.settle();
        let mut body = serde_json::to_value(&r.peers[0].doc().slides[0].notes).expect("json");
        body["body"]["insetL"] = json!(30.0);
        r.peers[0].run("slide.notes", json!({"index": 0, "body": body})).expect("body");
        r.peers[1].run("slide.notes", json!({"index": 0, "text": "Typed more"})).expect("type");
        r.settle();
        r.assert_converged();
        let n = &r.peers[0].doc().slides[0].notes;
        assert!(n.body.inset_l == Some(30.0), "the body properties landed (seed {seed})");
        assert!(n.text() == "Typed more", "the typing landed (seed {seed}): {:?}", n.text());
    }
}

// ---- Group, ungroup, regroup ----

#[test]
fn group_and_ungroup_are_shared_and_saved() {
    let mut r = Room::new(basic(), 2, 120);
    let doc = r.peers[0].doc();
    let (a, b) = (find(&doc, "alpha"), find(&doc, "beta"));
    let xa = shape_of(&doc, a).and_then(|s| s.xfrm).expect("placed");
    r.peers[0].run("arrange.group", json!({"ids": [a.0, b.0]})).expect("group is shared");
    r.settle();
    r.assert_converged();
    assert!(groups(&r.peers[1].doc()) == vec![vec!["alpha".to_owned(), "beta".to_owned()]], "the other peer sees the group");
    let back = saved(&r.peers[1].rebuilt());
    assert!(groups(&back) == vec![vec!["alpha".to_owned(), "beta".to_owned()]], "the saved file has the group");
    // The other peer ungroups it.
    let g = r.peers[1].doc().slides[0].shapes.iter().find(|s| s.is_group()).map(|s| s.id).expect("group");
    r.peers[1].run("arrange.ungroup", json!({"ids": [g.0]})).expect("ungroup is shared");
    r.settle();
    r.assert_converged();
    let doc = r.peers[0].doc();
    assert!(groups(&doc).is_empty(), "no group left");
    assert!(doc.slides[0].shapes.iter().any(|s| s.id == a) && doc.slides[0].shapes.iter().any(|s| s.id == b), "both shapes back on the slide");
    let x = shape_of(&doc, a).and_then(|s| s.xfrm).expect("placed");
    assert!((x.x - xa.x).abs() < 1e-6 && (x.y - xa.y).abs() < 1e-6, "alpha kept its place");
    let back = saved(&r.peers[0].rebuilt());
    assert!(groups(&back).is_empty() && texts(&back) == texts(&doc), "the saved file has the shapes ungrouped");
}

#[test]
fn undo_and_redo_of_a_group_are_shared() {
    let mut r = Room::new(basic(), 2, 121);
    let doc = r.peers[0].doc();
    let (a, b) = (find(&doc, "alpha"), find(&doc, "beta"));
    r.peers[0].run("arrange.group", json!({"ids": [a.0, b.0]})).expect("group");
    r.settle();
    r.peers[0].run("edit.undo", json!({})).expect("undo");
    r.settle();
    r.assert_converged();
    assert!(groups(&r.peers[1].doc()).is_empty(), "the undo took the group away everywhere");
    r.peers[0].run("edit.redo", json!({})).expect("redo");
    r.settle();
    r.assert_converged();
    assert!(groups(&r.peers[1].doc()).len() == 1, "the redo brought it back everywhere");
    assert!(groups(&saved(&r.peers[1].rebuilt())).len() == 1, "and is saved");
    // Regroup reads the engine's own undo history, which the live layer owns: still refused.
    assert!(r.peers[0].run("arrange.regroup", json!({})) == Err(deckcraft_live::NOT_YET_TEXT.to_owned()), "regroup is refused");
}

#[test]
fn concurrent_groups_moves_and_deletes_converge_and_lose_no_shape() {
    for seed in seeds_or(&[1, 2, 3, 4, 5, 6]) {
        let mut r = Room::new(basic(), 3, 130 + seed);
        let doc = r.peers[0].doc();
        let (a, b, c) = (find(&doc, "alpha"), find(&doc, "beta"), find(&doc, "gamma"));
        r.peers[0].run("arrange.group", json!({"ids": [a.0, b.0]})).expect("group");
        r.peers[1].run("arrange.group", json!({"ids": [a.0, c.0]})).expect("group");
        r.peers[2].run("shape.move", json!({"ids": [a.0], "dx": 25.0})).expect("move");
        r.settle();
        r.assert_converged();
        let doc = r.peers[0].doc();
        assert!(texts(&doc) == vec!["Three", "Two", "alpha", "beta", "gamma", "second"], "every shape once (seed {seed}): {:?}", texts(&doc));
        let ids: Vec<ShapeId> = all_shapes(&doc).into_iter().map(|(id, _)| id).collect();
        assert!(ids.len() == ids.iter().collect::<BTreeSet<_>>().len(), "no shape twice (seed {seed})");
        assert!(texts(&saved(&r.peers[2].rebuilt())) == texts(&doc), "the saved file has every shape (seed {seed})");
        // One ungroups what the other deletes from (a group of two or more: deleting the last
        // child takes the group with it, and an ungroup at the same time keeps the shapes).
        if let Some(g) = doc.slides[0].shapes.iter().find(|s| s.children().len() >= 2).map(|s| s.id) {
            let child = doc.slides[0].shape(g).map(|s| s.children()[0].id).expect("a child");
            r.peers[0].run("arrange.ungroup", json!({"ids": [g.0]})).expect("ungroup");
            r.peers[1].run("edit.delete", json!({"ids": [child.0]})).expect("delete");
            r.settle();
            r.assert_converged();
            assert!(shape_of(&r.peers[2].doc(), child).is_none(), "the deleted shape is gone (seed {seed})");
        }
    }
}

#[test]
fn group_of_a_placeholder_and_a_picture_is_shared() {
    let mut r = Room::new(picture_deck(), 2, 122);
    let doc = r.peers[0].doc();
    let pic = pictures(&doc)[0].id;
    let cap = find(&doc, "caption");
    r.peers[1].run("arrange.group", json!({"ids": [pic.0, cap.0]})).expect("group");
    r.settle();
    r.assert_converged();
    let back = saved(&r.peers[0].rebuilt());
    assert!(groups(&back) == vec![vec!["caption".to_owned()]] && pictures(&back).len() == 1, "the saved group holds the picture and the caption");
}

// ---- Pictures already in the deck ----

#[test]
fn picture_crop_and_corrections_are_shared_and_saved() {
    let mut r = Room::new(picture_deck(), 2, 140);
    let pic = pictures(&r.peers[0].doc())[0].id;
    r.peers[0].run("picture.crop", json!({"ids": [pic.0], "left": 0.25})).expect("crop is shared");
    r.settle();
    r.peers[1].run("picture.adjust", json!({"ids": [pic.0], "brightness": 0.4, "contrast": -0.2})).expect("adjust is shared");
    r.settle();
    r.peers[0].run("picture.recolor", json!({"ids": [pic.0], "preset": "grayscale"})).expect("recolor is shared");
    r.settle();
    r.peers[1].run("picture.transparentColor", json!({"ids": [pic.0], "color": "#FFFFFF"})).expect("transparent colour is shared");
    r.settle();
    r.assert_converged();
    let check = |p: &Presentation, what: &str| {
        let ShapeKind::Picture { fill } = &pictures(p)[0].kind else { panic!("picture") };
        assert!((fill.crop[0] - 0.25).abs() < 1e-3, "{what}: the crop");
        assert!((fill.adjust.brightness - 0.4).abs() < 1e-3 && (fill.adjust.contrast + 0.2).abs() < 1e-3, "{what}: the corrections");
        assert!(fill.adjust.grayscale, "{what}: the recolour");
        assert!(fill.adjust.clear_color.is_some(), "{what}: the transparent colour");
    };
    check(&r.peers[1].doc(), "the other peer");
    check(&saved(&r.peers[1].rebuilt()), "the saved file");
    r.peers[1].run("picture.reset", json!({"ids": [pic.0]})).expect("reset is shared");
    r.settle();
    r.assert_converged();
    let ShapeKind::Picture { fill } = &pictures(&r.peers[0].doc())[0].kind else { panic!("picture") };
    assert!(fill.crop == [0.0; 4] && !fill.adjust.grayscale, "the reset reached the other peer");
}

#[test]
fn concurrent_crop_and_recolour_of_one_picture_converge() {
    for seed in 1..5 {
        let mut r = Room::new(picture_deck(), 2, 150 + seed);
        let pic = pictures(&r.peers[0].doc())[0].id;
        r.peers[0].run("picture.crop", json!({"ids": [pic.0], "top": 0.1})).expect("crop");
        r.peers[1].run("picture.recolor", json!({"ids": [pic.0], "preset": "sepia"})).expect("recolor");
        r.settle();
        r.assert_converged();
    }
}

#[test]
fn slides_and_shapes_with_pictures_in_the_deck_are_copied_live() {
    let mut r = Room::new(picture_deck(), 2, 160);
    let pic = pictures(&r.peers[0].doc())[0].id;
    r.peers[0].run("slide.duplicate", json!({"index": 0})).expect("a slide with a picture is duplicated live");
    r.peers[1].run("edit.duplicate", json!({"ids": [pic.0]})).expect("a picture is duplicated live");
    r.settle();
    r.assert_converged();
    let doc = r.peers[0].doc();
    assert!(pictures(&doc).len() == 3, "three pictures: {}", pictures(&doc).len());
    assert!(doc.media.len() == r.peers[0].live.base().media.len(), "no new media item");
    let back = saved(&r.peers[0].rebuilt());
    assert!(pictures(&back).len() == 3, "the saved file has the three pictures");
}

#[test]
fn a_new_picture_file_is_still_refused_with_the_reason() {
    let mut r = Room::new(basic(), 2, 161);
    let before = r.peers[0].doc();
    let got = r.peers[0].run("insert.picture", json!({"data": PNG, "name": "dot.png"}));
    assert!(got == Err(MEDIA_TEXT.to_owned()), "refused with the reason: {got:?}");
    assert!(*r.peers[0].doc() == *before, "nothing changed");
}

#[test]
fn video_playback_options_are_shared_and_saved() {
    let bytes = deck_bytes(|s| {
        // An MP4 `ftyp` box: read as video/mp4, embedded even though it does not play.
        let mut mp4 = vec![0, 0, 0, 0x18];
        mp4.extend_from_slice(b"ftypmp42\0\0\0\0mp42isom");
        let data = deckcraft_engine::cmd::base64_encode(&mp4);
        s.execute("insert.video", &json!({"data": data, "name": "clip.mp4"})).expect("video");
    });
    let mut r = Room::new(bytes, 2, 170);
    let doc = r.peers[0].doc();
    let id = all_shapes(&doc).into_iter().find(|(_, s)| matches!(s.kind, ShapeKind::Media(_))).map(|(id, _)| id).expect("video");
    r.peers[0].run("media.options", json!({"ids": [id.0], "loop": true, "volume": 0.5, "trimStart": 1000})).expect("playback is shared");
    r.settle();
    r.assert_converged();
    let check = |p: &Presentation, what: &str| {
        let Some(ShapeKind::Media(m)) = shape_of(p, id).map(|s| s.kind) else { panic!("{what}: video") };
        assert!(m.loop_play && (m.volume - 0.5).abs() < 1e-3 && m.trim_start_ms == 1000, "{what}: the playback options");
    };
    check(&r.peers[1].doc(), "the other peer");
    check(&saved(&r.peers[1].rebuilt()), "the saved file");
}

// ---- Slides in a deck with sections ----

fn section_deck() -> Vec<u8> {
    deck_bytes(|s| {
        add_box(s, "one", [60.0, 60.0, 200.0, 80.0]);
        for t in ["two", "three", "four"] {
            s.execute("slide.new", &json!({"layout": "titleOnly", "title": t})).expect("slide");
        }
        s.execute("section.add", &json!({"name": "Part B", "at": 2})).expect("section");
        s.execute("slide.go", &json!({"index": 0})).expect("go");
    })
}

fn section_names(p: &Presentation) -> Vec<(String, usize)> {
    p.sections.iter().map(|s| (s.name.clone(), s.slides.len())).collect()
}

#[test]
fn slide_actions_in_a_deck_with_sections_are_shared_and_saved() {
    let mut r = Room::new(section_deck(), 2, 180);
    assert!(section_names(&r.peers[0].doc()) == vec![("Default Section".to_owned(), 2), ("Part B".to_owned(), 2)], "the base has two sections");
    r.peers[0].run("slide.move", json!({"from": 0, "to": 3})).expect("a move across sections is shared");
    r.settle();
    r.assert_converged();
    assert!(section_names(&r.peers[1].doc()) == vec![("Default Section".to_owned(), 1), ("Part B".to_owned(), 3)], "the moved slide joined Part B");
    r.peers[1].run("slide.new", json!({"layout": "titleOnly", "title": "five", "at": 1})).expect("new");
    r.settle();
    r.peers[0].run("slide.duplicate", json!({"index": 2})).expect("duplicate");
    r.settle();
    r.peers[1].run("slide.delete", json!({"index": 0})).expect("delete");
    r.settle();
    r.assert_converged();
    let doc = r.peers[0].doc();
    assert!(consistent(&doc), "sections follow the slides");
    let back = saved(&r.peers[1].rebuilt());
    assert!(section_names(&back) == section_names(&doc), "the saved file has the sections");
    // The file numbers slides anew: compare the slides by their titles, in order.
    let titles = |p: &Presentation| -> Vec<String> { p.slides.iter().map(|s| texts_of(&s.shapes)).collect() };
    assert!(titles(&back) == titles(&doc), "and the slides in order");
    // Undo of the delete brings the slide back into its section.
    r.peers[1].run("edit.undo", json!({})).expect("undo");
    r.settle();
    r.assert_converged();
    assert!(consistent(&r.peers[0].doc()), "still consistent after the undo");
}

#[test]
fn concurrent_slide_moves_across_sections_keep_sections_whole() {
    for seed in seeds_or(&[1, 2, 3, 4, 5, 6, 7, 8]) {
        let mut r = Room::new(section_deck(), 3, 190 + seed);
        // Slide 1 to the end of the first section, slide 4 to the start of the second: both land
        // in the same gap.
        r.peers[0].run("slide.move", json!({"from": 0, "to": 1})).expect("move");
        r.peers[1].run("slide.move", json!({"from": 3, "to": 2})).expect("move");
        r.peers[2].run("slide.new", json!({"layout": "titleOnly", "title": "new", "at": 2})).expect("new");
        r.settle();
        r.assert_converged();
        let doc = r.peers[0].doc();
        assert!(consistent(&doc), "each section is one run in deck order (seed {seed}): {:?}", doc.sections);
        assert!(doc.slides.len() == 5, "every slide once (seed {seed})");
        let back = saved(&r.peers[2].rebuilt());
        assert!(section_names(&back) == section_names(&doc), "the saved file has the sections (seed {seed})");
    }
}

#[test]
fn custom_shows_lose_a_deleted_slide_and_get_it_back() {
    let bytes = deck_bytes(|s| {
        for t in ["two", "three"] {
            s.execute("slide.new", &json!({"layout": "titleOnly", "title": t})).expect("slide");
        }
        s.execute("show.customShow", &json!({"name": "Short", "slides": [0, 2]})).expect("custom show");
    });
    let mut r = Room::new(bytes, 2, 200);
    let shows = r.peers[0].doc().custom_shows.clone();
    assert!(shows.len() == 1 && shows[0].slides.len() == 2, "the base has the custom show: {shows:?}");
    let gone: SlideId = r.peers[0].doc().slides[2].id;
    r.peers[0].run("slide.delete", json!({"index": 2})).expect("delete is shared");
    r.settle();
    r.assert_converged();
    assert!(!r.peers[1].doc().custom_shows[0].slides.contains(&gone), "the show lost the slide");
    assert!(saved(&r.peers[1].rebuilt()).custom_shows[0].slides.len() == 1, "and is saved so");
    r.peers[0].run("edit.undo", json!({})).expect("undo");
    r.settle();
    r.assert_converged();
    assert!(r.peers[1].doc().custom_shows == shows, "the slide is back in the show");
}

#[test]
fn slides_in_a_deck_with_inconsistent_sections_are_still_refused() {
    // A section list that leaves a slide out: nothing can be derived from it, so slide changes
    // stay refused, with the reason.
    let mut p = deckcraft_pptx::import(&basic()).expect("open");
    let first = p.slides[0].id;
    p.sections = vec![Section { name: "Only one".into(), slides: vec![first] }];
    let bytes = deckcraft_pptx::export(&p).expect("save");
    let mut r = Room::new(bytes, 2, 201);
    if r.peers[0].doc().sections.len() != 1 || consistent(&r.peers[0].doc()) {
        // The reader repaired the list: nothing to check here.
        return;
    }
    let before = r.peers[0].doc();
    let got = r.peers[0].run("slide.new", json!({"layout": "titleOnly", "at": 1}));
    assert!(got == Err(SECTIONS_TEXT.to_owned()), "refused with the reason: {got:?}");
    assert!(*r.peers[0].doc() == *before, "the deck is put back");
}

// ---- Slides from an outline, merge shapes ----

#[test]
fn slides_from_an_outline_are_shared_and_saved() {
    let mut r = Room::new(section_deck(), 2, 210);
    r.peers[0].run("slide.go", json!({"index": 2})).expect("go");
    r.peers[0].run("slide.fromOutline", json!({"text": "Alpha\n\tpoint\nBeta"})).expect("outline is shared");
    r.settle();
    r.assert_converged();
    let doc = r.peers[1].doc();
    assert!(doc.slides.len() == 6 && consistent(&doc), "two new slides, in a section");
    assert!(saved(&r.peers[1].rebuilt()).slides.len() == 6, "and saved");
}

#[test]
fn merge_shapes_is_shared_and_saved() {
    let mut r = Room::new(basic(), 2, 220);
    let doc = r.peers[0].doc();
    let (a, b) = (find(&doc, "alpha"), find(&doc, "beta"));
    r.peers[0].run("shape.move", json!({"ids": [b.0], "dx": -200.0})).expect("overlap");
    r.peers[0].run("shape.merge", json!({"op": "union", "ids": [a.0, b.0]})).expect("merge is shared");
    r.settle();
    r.assert_converged();
    let doc = r.peers[1].doc();
    assert!(shape_of(&doc, a).is_none() && shape_of(&doc, b).is_none(), "the operands went");
    let back = saved(&r.peers[1].rebuilt());
    assert!(back.slides[0].shapes.len() == doc.slides[0].shapes.len(), "the saved slide has the merged shape");
}

// ---- A seeded mix of the new commands with the old ones ----

#[test]
fn random_groups_pictures_and_section_moves_converge() {
    let base = deck_bytes(|s| {
        add_box(s, "a", [40.0, 40.0, 120.0, 60.0]);
        add_box(s, "b", [200.0, 40.0, 120.0, 60.0]);
        add_box(s, "c", [40.0, 200.0, 120.0, 60.0]);
        s.execute("insert.picture", &json!({"data": PNG, "name": "dot.png", "rect": [400.0, 200.0, 100.0, 100.0]})).expect("picture");
        for t in ["two", "three", "four"] {
            s.execute("slide.new", &json!({"layout": "titleAndContent", "title": t, "body": "x"})).expect("slide");
        }
        s.execute("section.add", &json!({"name": "Back", "at": 2})).expect("section");
        s.execute("slide.go", &json!({"index": 0})).expect("go");
    });
    for seed in seeds_or(&[1, 2, 3, 4]) {
        let mut r = Room::new(base.clone(), 3, 300 + seed);
        let mut rng = Rng(seed);
        for _round in 0..12 {
            for p in &mut r.peers {
                let doc = p.doc();
                let k = rng.below(doc.slides.len());
                let top: Vec<ShapeId> = doc.slides.get(k).map(|s| s.shapes.iter().map(|x| x.id).collect()).unwrap_or_default();
                let _ = p.run("slide.go", json!({"index": k}));
                let pick = |rng: &mut Rng| top.get(rng.below(top.len())).copied();
                let _ = match rng.below(9) {
                    0 if top.len() >= 2 => {
                        let (x, y) = (pick(&mut rng), pick(&mut rng));
                        match (x, y) {
                            (Some(x), Some(y)) if x != y => p.run("arrange.group", json!({"ids": [x.0, y.0]})),
                            _ => Ok(json!(null)),
                        }
                    }
                    1 => match doc.slides[k].shapes.iter().find(|s| s.is_group()) {
                        Some(g) => p.run("arrange.ungroup", json!({"ids": [g.id.0]})),
                        None => Ok(json!(null)),
                    },
                    2 => match pick(&mut rng) {
                        Some(x) => p.run("shape.move", json!({"ids": [x.0], "dx": 10.0})),
                        None => Ok(json!(null)),
                    },
                    3 => match pictures(&doc).first() {
                        Some(pic) => p.run("picture.adjust", json!({"ids": [pic.id.0], "brightness": rng.below(10) as f64 / 10.0})),
                        None => Ok(json!(null)),
                    },
                    4 => p.run("slide.move", json!({"from": k, "to": rng.below(doc.slides.len())})),
                    5 => p.run("slide.new", json!({"layout": "titleOnly", "title": "n"})),
                    6 if doc.slides.len() > 2 => p.run("slide.delete", json!({"index": k})),
                    7 => p.run("edit.undo", json!({})),
                    _ => match pick(&mut rng) {
                        Some(x) => p.run("edit.delete", json!({"ids": [x.0]})),
                        None => Ok(json!(null)),
                    },
                };
            }
            if rng.chance(50) {
                r.pump_all();
            } else {
                r.settle();
            }
        }
        r.settle();
        r.assert_converged();
        let doc = r.peers[0].doc();
        assert!(consistent(&doc), "sections stay whole (seed {seed})");
        let ids: Vec<ShapeId> = all_shapes(&doc).into_iter().map(|(id, _)| id).collect();
        assert!(ids.len() == ids.iter().collect::<BTreeSet<_>>().len(), "no shape twice (seed {seed})");
        let back = saved(&r.peers[1].rebuilt());
        assert!(
            back.slides.len() == doc.slides.len() && section_names(&back) == section_names(&doc),
            "the saved file matches (seed {seed}): {:?} against {:?}",
            back.sections,
            doc.sections
        );
    }
}
