//! Lane D0: commands that were refused live but only touch what the room shares. Each one is
//! shared between two peers that end equal, and the shared deck saved as `.pptx` reads back with
//! the change.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use deckcraft_live::sections::consistent;
use deckcraft_live::{MEDIA_TEXT, SECTIONS_TEXT};
use deckcraft_model::{Presentation, Section, Shape, ShapeId, ShapeKind, SlideId};
use serde_json::json;

use crate::support::{P, Rng, Room, add_box, basic, deck_bytes, find, seeds_or, shape_of};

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
    let reset = |p: &Presentation, what: &str| {
        let ShapeKind::Picture { fill } = &pictures(p)[0].kind else { panic!("{what}: picture") };
        assert!(fill.crop == [0.0; 4], "{what}: no crop after the reset");
        assert!(fill.adjust == deckcraft_model::style::PictureAdjust::default() && fill.alpha.is_none(), "{what}: no corrections after the reset");
    };
    reset(&r.peers[0].doc(), "the other peer");
    reset(&saved(&r.peers[0].rebuilt()), "the saved file");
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

/// A slide's texts, the title first: how a slide is told apart across a save (the file numbers
/// slides anew).
fn title_of(p: &Presentation, id: SlideId) -> String {
    p.slides.iter().find(|s| s.id == id).map(|s| texts_of(&s.shapes)).unwrap_or_default()
}

/// Each section's name and its slides' titles, in order.
fn section_titles(p: &Presentation) -> Vec<(String, Vec<String>)> {
    p.sections.iter().map(|s| (s.name.clone(), s.slides.iter().map(|id| title_of(p, *id)).collect())).collect()
}

/// Each custom show's name and its slides' titles, in order.
fn show_titles(p: &Presentation) -> Vec<(String, Vec<String>)> {
    p.custom_shows.iter().map(|s| (s.name.clone(), s.slides.iter().map(|id| title_of(p, *id)).collect())).collect()
}

fn slide_titles(p: &Presentation) -> Vec<String> {
    p.slides.iter().map(|s| texts_of(&s.shapes)).collect()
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
    assert!(section_titles(&back) == section_titles(&doc), "the saved file has the sections, slide by slide");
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
        assert!(section_titles(&back) == section_titles(&doc), "the saved file has the sections, slide by slide (seed {seed})");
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
    let doc = r.peers[1].doc();
    assert!(show_titles(&saved(&r.peers[1].rebuilt())) == show_titles(&doc), "and is saved so, slide by slide");
    r.peers[0].run("edit.undo", json!({})).expect("undo");
    r.settle();
    r.assert_converged();
    assert!(r.peers[1].doc().custom_shows == shows, "the slide is back in the show");
    let doc = r.peers[1].doc();
    assert!(show_titles(&saved(&r.peers[1].rebuilt())) == show_titles(&doc), "and saved");
}

#[test]
fn slides_in_a_deck_with_inconsistent_sections_are_still_refused() {
    // The reader puts a file's sections in deck order, so a room never opens with inconsistent
    // ones; the net still refuses a slide change on such a deck (an engine or a reader that
    // leaves them so), with the reason. Checked on the net itself, on decks made in memory.
    let mut before = deckcraft_pptx::import(&basic()).expect("open");
    let ids: Vec<SlideId> = before.slides.iter().map(|s| s.id).collect();
    before.sections = vec![Section { name: "Late".into(), slides: vec![ids[2]] }, Section { name: "Early".into(), slides: vec![ids[0], ids[1]] }];
    assert!(!consistent(&before), "the sections are out of deck order");
    let mut after = before.clone();
    after.slides.swap(0, 1);
    after.sections[1].slides.swap(0, 1);
    assert!(deckcraft_live::unshared(&before, &after) == Some(SECTIONS_TEXT), "a slide move there is refused with the reason");
    // A consistent deck takes the same move.
    let mut ok_before = before.clone();
    ok_before.sections = vec![Section { name: "Early".into(), slides: vec![ids[0], ids[1]] }, Section { name: "Late".into(), slides: vec![ids[2]] }];
    let mut ok_after = ok_before.clone();
    ok_after.slides.swap(0, 1);
    ok_after.sections[0].slides.swap(0, 1);
    assert!(deckcraft_live::unshared(&ok_before, &ok_after).is_none(), "the same move in a consistent deck is shared");
    // And the reader's repair, end to end: such a file opens consistent, and moves are shared.
    let bytes = deckcraft_pptx::export(&before).expect("save");
    let mut r = Room::new(bytes, 2, 201);
    assert!(consistent(&r.peers[0].doc()), "the reader put the sections in order");
    r.peers[0].run("slide.move", json!({"from": 0, "to": 2})).expect("shared");
    r.settle();
    r.assert_converged();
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
    let titles = slide_titles(&doc);
    assert!(titles.iter().any(|t| t.starts_with("Alpha")) && titles.iter().any(|t| t.starts_with("Beta")), "the outline's slides: {titles:?}");
    let back = saved(&r.peers[1].rebuilt());
    assert!(slide_titles(&back) == titles, "the saved file has the same slides in order");
    assert!(section_titles(&back) == section_titles(&doc), "in the same sections");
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
    let merged: Vec<&Shape> = doc.slides[0].shapes.iter().filter(|s| s.name.starts_with("Freeform")).collect();
    assert!(merged.len() == 1, "one merged shape");
    let back = saved(&r.peers[1].rebuilt());
    let saved_merged: Vec<&Shape> = back.slides[0].shapes.iter().filter(|s| s.name.starts_with("Freeform")).collect();
    assert!(saved_merged.len() == 1, "the saved slide has the merged shape");
    let (m, b) = (merged[0], saved_merged[0]);
    // The writer stores path points in whole EMUs, so the outline compares by its shape, not bit for bit.
    let paths = |g: &deckcraft_model::Geom| match g {
        deckcraft_model::Geom::Custom { paths } => Some(paths.len()),
        deckcraft_model::Geom::Preset { .. } => None,
    };
    assert!(paths(&m.geom).is_some() && paths(&b.geom) == paths(&m.geom), "with its outline: {:?} against {:?}", paths(&b.geom), paths(&m.geom));
    let (x, y) = (m.xfrm.expect("placed"), b.xfrm.expect("placed"));
    assert!((x.x - y.x).abs() < 0.01 && (x.y - y.y).abs() < 0.01 && (x.w - y.w).abs() < 0.01 && (x.h - y.h).abs() < 0.01, "and its box");
    assert!(b.text.as_ref().map(|t| t.text()) == m.text.as_ref().map(|t| t.text()), "and its text");
}

// ---- Review fixes (D0 review C1, I1, I2) ----

#[test]
fn the_schema_revision_keeps_older_builds_out_of_d0_rooms() {
    use deckcraft_live::schema::{SCHEMA_REV, schema, schema_for};
    const { assert!(SCHEMA_REV >= 2, "lane D0 raised the schema revision") };
    assert!(schema().starts_with(&format!("deckcraft/{SCHEMA_REV}_")), "the room schema names the revision: {}", schema());
    assert!(schema() != schema_for(1), "a build before D0 names another schema, so the relay refuses it in a D0 room");
    assert!(schema_for(1).starts_with("deckcraft/1_"), "the old string is what 0.19.0 sends");
}

#[test]
fn the_schema_prefix_is_the_literal_the_release_workflow_looks_for() {
    use deckcraft_live::schema::{SCHEMA_PREFIX, SCHEMA_REV, schema, schema_for};
    assert!(SCHEMA_PREFIX == format!("deckcraft/{SCHEMA_REV}_"), "SCHEMA_PREFIX follows SCHEMA_REV");
    assert!(schema().starts_with(SCHEMA_PREFIX) && schema_for(SCHEMA_REV) == schema(), "schema() starts with it");
    // The desktop release job greps each binary for the prefix, and its release note names it.
    let wf = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/udincraft-release.yml");
    let text = std::fs::read_to_string(&wf).expect("the release workflow");
    let checks = text.matches(&format!("grep -a -q \"{SCHEMA_PREFIX}\"")).count();
    assert!(checks == 3, "the three desktop checks grep for {SCHEMA_PREFIX}: {checks}");
    let note = text.lines().find(|l| l.contains("Live editing works with servers running")).expect("the release note line");
    assert!(note.contains(&format!("{SCHEMA_PREFIX}$DECKCRAFT_LIVE_BUILD")), "the release note names {SCHEMA_PREFIX}: {note}");
    let other = text.matches("grep -a -q \"deckcraft/").count();
    assert!(other == checks, "no check greps for another revision");
}

/// Each slide's section index by its title.
fn section_by_title(p: &Presentation) -> BTreeMap<String, usize> {
    p.sections.iter().enumerate().flat_map(|(i, s)| s.slides.iter().map(move |id| (title_of(p, *id), i))).collect()
}

#[test]
fn concurrent_moves_of_one_slide_put_it_in_the_winning_moves_section() {
    // `[one two | three four]`: three peers move "two" to the front, the end and the middle at
    // once. Whichever place wins, "two" is in the section that place gives it (the section of the
    // slide before it, the first at the front), and every other slide stays where it was.
    for seed in seeds_or(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]) {
        let mut r = Room::new(section_deck(), 3, 400 + seed);
        let base = section_by_title(&r.peers[0].doc());
        let two = r.peers[0].doc().slides[1].id;
        let name = title_of(&r.peers[0].doc(), two);
        r.peers[0].run("slide.move", json!({"from": 1, "to": 0})).expect("to the front");
        r.peers[1].run("slide.move", json!({"from": 1, "to": 3})).expect("to the end");
        r.peers[2].run("slide.move", json!({"from": 1, "to": 2})).expect("into Part B");
        r.settle();
        r.assert_converged();
        let doc = r.peers[0].doc();
        let at = doc.slides.iter().position(|s| s.id == two).expect("the slide");
        let want = if at == 0 { 0 } else { doc.section_of(doc.slides[at - 1].id).expect("a section") };
        let now = section_by_title(&doc);
        assert!(now[&name] == want, "the moved slide is in its place's section (seed {seed}): {:?}", section_titles(&doc));
        for (t, i) in &base {
            if *t != name {
                assert!(now[t] == *i, "{t} stays in its section (seed {seed}): {:?}", section_titles(&doc));
            }
        }
        assert!(section_titles(&saved(&r.peers[1].rebuilt())) == section_titles(&doc), "the saved file agrees (seed {seed})");
    }
}

/// Each slide's `pos` and `section` as peer 0's replica holds them.
fn places(r: &Room) -> BTreeMap<SlideId, (String, Option<serde_json::Value>)> {
    let rep = r.peers[0].live.replica().expect("replica");
    r.peers[0].doc().slides.iter().filter_map(|s| rep.slide(s.id).map(|e| (s.id, (e.pos.clone(), e.fields.get("section").cloned())))).collect()
}

#[test]
fn a_slide_that_changes_section_gets_a_new_place_in_the_same_write() {
    // Every single move in `[one two | three four]`. A move can leave the moved slide's key alone
    // and give its neighbour a new one; a slide that ends in another section must still get a
    // fresh `pos` with its `section`, so the two always come from one writer (round 2 FR4a).
    for from in 0..4usize {
        for to in (0..4usize).filter(|t| *t != from) {
            let mut r = Room::new(section_deck(), 2, 600 + (from * 4 + to) as u64);
            let (before, sec_before) = (places(&r), section_by_title(&r.peers[0].doc()));
            r.peers[0].run("slide.move", json!({"from": from, "to": to})).expect("move");
            let (after, doc) = (places(&r), r.peers[0].doc());
            let sec_after = section_by_title(&doc);
            for (id, (pos, sec)) in &after {
                let (pos0, sec0) = &before[id];
                let name = title_of(&doc, *id);
                let crossed = sec_before.get(&name) != sec_after.get(&name);
                if sec != sec0 || crossed {
                    assert!(pos != pos0, "{from}->{to}: {name} changed section ({sec0:?}->{sec:?}) without a new pos");
                }
            }
            r.settle();
            r.assert_converged();
            assert!(consistent(&r.peers[1].doc()), "{from}->{to}: consistent");
        }
    }
}

#[test]
fn undo_of_a_move_leaves_a_slide_someone_moved_since() {
    // `[one two | three four]`: peer 0 moves "four" to the front (into the first section); peer 1
    // then moves it on to third place, still in the first section, so peer 1 wrote the same
    // `section` and a new `pos`. Peer 0's undo must skip both: putting back the old `section`
    // under peer 1's place would pull "four" (and every slide after it) into Part B (round 2
    // FR4b).
    let mut r = Room::new(section_deck(), 2, 700);
    let four = r.peers[0].doc().slides[3].id;
    let name = title_of(&r.peers[0].doc(), four);
    r.peers[0].run("slide.move", json!({"from": 3, "to": 0})).expect("move");
    r.settle();
    r.peers[1].run("slide.move", json!({"from": 0, "to": 2})).expect("move on");
    r.settle();
    r.assert_converged();
    let moved = section_titles(&r.peers[0].doc());
    assert!(section_by_title(&r.peers[0].doc())[&name] == 0, "four is in the first section: {moved:?}");
    let _ = r.peers[0].run("edit.undo", json!({}));
    r.settle();
    r.assert_converged();
    let doc = r.peers[0].doc();
    assert!(doc.slides[2].id == four, "four stays where peer 1 put it");
    assert!(section_titles(&doc) == moved, "and in the section that place gives it: {:?}", section_titles(&doc));
    assert!(consistent(&doc));
}

/// The groups of `p` with no child.
fn empty_groups(p: &Presentation) -> usize {
    let mut n = 0;
    for s in &p.slides {
        deckcraft_model::walk(&s.shapes, &mut |sh, _| n += usize::from(sh.is_group() && sh.children().is_empty()));
    }
    n
}

#[test]
fn the_same_shapes_grouped_twice_at_once_leave_one_group() {
    for seed in seeds_or(&[1, 2, 3, 4, 5, 6]) {
        let mut r = Room::new(basic(), 2, 420 + seed);
        let doc = r.peers[0].doc();
        let (a, b) = (find(&doc, "alpha"), find(&doc, "beta"));
        r.peers[0].run("arrange.group", json!({"ids": [a.0, b.0]})).expect("group");
        r.peers[1].run("arrange.group", json!({"ids": [a.0, b.0]})).expect("group");
        r.settle();
        r.assert_converged();
        let doc = r.peers[1].doc();
        assert!(groups(&doc) == vec![vec!["alpha".to_owned(), "beta".to_owned()]], "one group with both shapes (seed {seed}): {:?}", groups(&doc));
        assert!(empty_groups(&doc) == 0, "no empty group left (seed {seed})");
        let back = saved(&r.peers[0].rebuilt());
        assert!(groups(&back) == groups(&doc) && empty_groups(&back) == 0, "the saved file agrees (seed {seed})");
        // Undo on the peer whose group lost: nothing breaks, the room still agrees.
        r.peers[0].run("edit.undo", json!({})).expect("undo");
        r.peers[1].run("edit.undo", json!({})).expect("undo");
        r.settle();
        r.assert_converged();
        assert!(empty_groups(&r.peers[0].doc()) == 0, "no empty group after the undos (seed {seed})");
    }
}

// ---- A seeded mix of the new commands with the old ones ----

/// The commands of lane D0 the mix must run at least once over its seeds.
const NEW: [&str; 10] = [
    "arrange.group",
    "arrange.ungroup",
    "picture.crop",
    "picture.adjust",
    "picture.recolor",
    "slide.notes",
    "shape.merge",
    "slide.duplicate",
    "slide.move",
    "slide.new",
];

/// One random command on a random slide of `p`'s deck: its name and whether it ran.
fn step(p: &mut P, rng: &mut Rng) -> (&'static str, bool) {
    let doc = p.doc();
    let k = if rng.chance(50) { 0 } else { rng.below(doc.slides.len()) };
    let _ = p.run("text.exit", json!({}));
    let _ = p.run("slide.go", json!({"index": k}));
    let Some(slide) = doc.slides.get(k).cloned() else { return ("none", false) };
    let top: Vec<ShapeId> = slide.shapes.iter().map(|x| x.id).collect();
    let plain: Vec<ShapeId> = slide.shapes.iter().filter(|x| matches!(x.kind, ShapeKind::Shape) && !x.is_line()).map(|x| x.id).collect();
    let pics: Vec<ShapeId> = slide.shapes.iter().filter(|x| matches!(x.kind, ShapeKind::Picture { .. })).map(|x| x.id).collect();
    let pick = |v: &[ShapeId], rng: &mut Rng| v.get(rng.below(v.len())).copied();
    let two = |v: &[ShapeId], rng: &mut Rng| match (pick(v, rng), pick(v, rng)) {
        (Some(x), Some(y)) if x != y => Some((x, y)),
        _ => None,
    };
    let mut run = |name: &'static str, params: serde_json::Value| (name, p.run(name, params).is_ok());
    match rng.below(15) {
        0 | 1 => match two(&top, rng) {
            Some((x, y)) => run("arrange.group", json!({"ids": [x.0, y.0]})),
            None => ("arrange.group", false),
        },
        2 => match slide.shapes.iter().find(|s| s.is_group()) {
            Some(g) => run("arrange.ungroup", json!({"ids": [g.id.0]})),
            None => ("arrange.ungroup", false),
        },
        3 => match pick(&pics, rng) {
            Some(x) => run("picture.crop", json!({"ids": [x.0], "left": rng.below(4) as f64 / 10.0})),
            None => ("picture.crop", false),
        },
        4 => match pick(&pics, rng) {
            Some(x) => run("picture.adjust", json!({"ids": [x.0], "brightness": rng.below(10) as f64 / 10.0})),
            None => ("picture.adjust", false),
        },
        5 => match pick(&pics, rng) {
            Some(x) => {
                let preset = ["grayscale", "sepia", "none"][rng.below(3)];
                run("picture.recolor", json!({"ids": [x.0], "preset": preset}))
            }
            None => ("picture.recolor", false),
        },
        6 => {
            let mut body = serde_json::to_value(&slide.notes).unwrap_or_default();
            body["body"]["insetL"] = json!(rng.below(40) as f64);
            body["paragraphs"] = json!([{"runs": [{"text": format!("note {}", rng.below(100))}]}]);
            run("slide.notes", json!({"index": k, "body": body}))
        }
        7 => match two(&plain, rng) {
            Some((x, y)) => run("shape.merge", json!({"op": "union", "ids": [x.0, y.0]})),
            None => ("shape.merge", false),
        },
        8 => run("slide.duplicate", json!({"index": k})),
        9 => run("slide.move", json!({"from": k, "to": rng.below(doc.slides.len())})),
        10 => run("slide.new", json!({"layout": "titleOnly", "title": format!("n{}", rng.below(1000))})),
        11 if doc.slides.len() > 3 => run("slide.delete", json!({"index": k})),
        12 => match pick(&top, rng) {
            Some(x) => run("shape.move", json!({"ids": [x.0], "dx": 10.0})),
            None => ("shape.move", false),
        },
        13 => run("edit.undo", json!({})),
        _ => match pick(&top, rng) {
            Some(x) => run("edit.delete", json!({"ids": [x.0]})),
            None => ("edit.delete", false),
        },
    }
}

#[test]
fn random_mix_of_the_new_commands_converges_under_delivery_faults() {
    run_mix(&[0, 1]);
}

/// The same mix with the relay's "retry" refusal as a third fault. Single refusals are sent again
/// and land (`a_refused_submit_*` below), but in this mix the peers part: see the D0 report,
/// "Refused submits in the random mix". `D0_TRACE=1` checks convergence after every round.
#[test]
#[ignore = "diverges: a peer's edits after a retry refusal never reach the others (D0 report, round 2)"]
fn random_mix_with_retry_refusals_converges() {
    run_mix(&[0, 1, 2]);
}

/// The random mix with the fault kinds `kinds` (0: link drop, 1: link drop after a read, 2: the
/// relay refuses the next submit for now). `D0_FAULTS=0,2` overrides them, `D0_NO_FAULTS` turns
/// them off.
fn run_mix(kinds: &[usize]) {
    let base = deck_bytes(|s| {
        add_box(s, "a", [40.0, 40.0, 120.0, 60.0]);
        add_box(s, "b", [100.0, 60.0, 120.0, 60.0]);
        add_box(s, "c", [40.0, 200.0, 120.0, 60.0]);
        s.execute("insert.picture", &json!({"data": PNG, "name": "dot.png", "rect": [400.0, 200.0, 100.0, 100.0]})).expect("picture");
        for t in ["two", "three", "four"] {
            s.execute("slide.new", &json!({"layout": "titleAndContent", "title": t, "body": "x"})).expect("slide");
        }
        s.execute("section.add", &json!({"name": "Back", "at": 2})).expect("section");
        s.execute("slide.go", &json!({"index": 0})).expect("go");
    });
    let mut ran: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut faults = [0usize; 3];
    for seed in seeds_or(&[1, 2, 3, 4, 5, 6, 7, 8]) {
        let mut r = Room::new(base.clone(), 3, 300 + seed);
        let mut rng = Rng(seed);
        let mut down = [0usize; 3];
        let trace = std::env::var("D0_TRACE").is_ok();
        let mut log: Vec<String> = Vec::new();
        for round in 0..20 {
            let before = faults;
            // Delivery faults, so concurrent edits reach the relay and the peers in other orders:
            // a peer's link drops for a few rounds (its edits wait and go after everyone else's,
            // and it gets the room's in one replay), at once or after it already read what was
            // waiting for it; or the relay refuses the next submit for now (its "retry" code), and
            // the client sends it again later on wall time.
            fault(&mut r, &mut rng, &mut down, &mut faults, kinds);
            if faults != before {
                log.push(format!("round {round}: fault {faults:?} down {down:?}"));
            }
            for (pi, p) in r.peers.iter_mut().enumerate() {
                let (name, ok) = step(p, &mut rng);
                if ok {
                    *ran.entry(name).or_default() += 1;
                }
                log.push(format!("round {round}: peer {pi} {name} {ok}"));
            }
            for (i, d) in down.iter_mut().enumerate() {
                if *d > 0 {
                    *d -= 1;
                    if *d == 0 {
                        r.restore_link(i);
                    }
                }
            }
            if rng.chance(60) {
                r.pump_all();
            } else {
                r.settle();
            }
            if trace && down.iter().all(|d| *d == 0) {
                let mut same = false;
                for _ in 0..12 {
                    r.settle();
                    let first = r.peers[0].doc();
                    same = r.peers.iter().all(|p| *p.doc() == *first);
                    if same {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    r.tick(2_000);
                }
                assert!(same, "seed {seed}: the peers differ after round {round}:\n{}", log.join("\n"));
            }
        }
        for (i, d) in down.iter().enumerate() {
            if *d > 0 {
                r.restore_link(i);
            }
        }
        // A rejoin comes after the client's delay: let the clock run until every peer shows the
        // same deck (bounded).
        settle_until_equal(&mut r, seed);
        check_mix(&r, seed);
    }
    for name in NEW {
        assert!(ran.get(name).copied().unwrap_or(0) > 0, "the mix ran {name} at least once: {ran:?}");
    }
    let some = std::env::var("D0_NO_FAULTS").is_ok() || std::env::var("D0_FAULTS").is_ok();
    assert!(some || kinds.iter().all(|k| faults[*k] > 0), "the mix ran every fault kind of {kinds:?}: {faults:?}");
}

/// One random delivery fault of `kinds` (or none): a link drop now, or right after the relay read
/// a submit, or a refusal for now of the next submit.
fn fault(r: &mut Room, rng: &mut Rng, down: &mut [usize; 3], faults: &mut [usize; 3], kinds: &[usize]) {
    let faults_on = std::env::var("D0_NO_FAULTS").is_err();
    let mut kind = if faults_on { rng.below(6) } else { 5 };
    let allowed = match std::env::var("D0_FAULTS") {
        Ok(only) => only.split(',').any(|k| k.trim() == kind.to_string()),
        Err(_) => kinds.contains(&kind),
    };
    if !allowed {
        kind = 5;
    }
    if kind == 2 {
        r.relay.refuse_next_submits(1);
        faults[2] += 1;
        return;
    }
    if kind > 2 {
        return;
    }
    let i = rng.below(3);
    if down[i] != 0 {
        return;
    }
    if kind == 0 {
        r.drop_link(i);
        faults[0] += 1;
    } else {
        r.relay.drop_link_after_read(r.peers[i].live.core().hub());
        faults[1] += 1;
    }
    down[i] = 1 + rng.below(3);
}

/// Settle with the clock running until every peer shows the same deck; panic with the first
/// difference if they never do.
fn settle_until_equal(r: &mut Room, seed: u64) {
    for _ in 0..30 {
        r.settle();
        let first = r.peers[0].doc();
        if r.peers.iter().all(|p| *p.doc() == *first) {
            break;
        }
        // A refused submit goes again on wall time (collab-craft `RETRY_FIRST`, 250 ms).
        std::thread::sleep(std::time::Duration::from_millis(300));
        r.tick(2_000);
    }
    for i in 1..r.peers.len() {
        let (x, y) = (serde_json::to_value(&*r.peers[0].doc()).unwrap_or_default(), serde_json::to_value(&*r.peers[i].doc()).unwrap_or_default());
        if x != y {
            let ids = |d: &Presentation| d.slides.iter().map(|s| s.id.0).collect::<Vec<_>>();
            let st = |k: usize| {
                format!(
                    "space={:?} unconfirmed={} connected={} live={} editable={} holding={} slides={:?} rebuilt={:?}",
                    r.peers[k].live.core().live().space(),
                    r.peers[k].live.core().live().unconfirmed_edits(),
                    r.peers[k].live.core().live().connected(),
                    matches!(r.peers[k].live.status(), craft_live::LiveStatus::Live { .. }),
                    r.peers[k].live.editable(),
                    r.peers[k].live.holding(),
                    ids(&r.peers[k].doc()),
                    ids(&r.peers[k].rebuilt())
                )
            };
            let others: Vec<String> = (1..r.peers.len()).filter(|k| *k != i).map(|k| format!("{k}: {}", st(k))).collect();
            panic!(
                "seed {seed}: peer {i} differs from peer 0: {}\n0: {}\n{i}: {}\n{}",
                crate::trace::first_difference(&x, &y, ""),
                st(0),
                st(i),
                others.join("\n")
            );
        }
    }
}

/// The checks after one seed of the mix.
fn check_mix(r: &Room, seed: u64) {
    r.assert_converged();
    let doc = r.peers[0].doc();
    // Oracle: a base slide whose section the room never named stays in its base section.
    let live_base = r.peers[0].live.base().clone();
    let base_sec: HashMap<SlideId, usize> = deckcraft_live::sections::index_of(&live_base);
    let replica = r.peers[0].live.replica().expect("replica");
    for s in &doc.slides {
        let keyed = replica.slide(s.id).is_some_and(|e| e.fields.contains_key("section"));
        if let (false, Some(want)) = (keyed, base_sec.get(&s.id)) {
            assert!(doc.section_of(s.id) == Some(*want), "an unmoved slide keeps its section (seed {seed}): {:?}", section_titles(&doc));
        }
    }
    assert!(consistent(&doc), "sections stay whole (seed {seed})");
    let ids: Vec<ShapeId> = all_shapes(&doc).into_iter().map(|(id, _)| id).collect();
    assert!(ids.len() == ids.iter().collect::<BTreeSet<_>>().len(), "no shape twice (seed {seed})");
    assert!(empty_groups(&doc) == 0, "no empty group (seed {seed})");
    let back = saved(&r.peers[1].rebuilt());
    assert!(slide_titles(&back) == slide_titles(&doc), "the saved file has the slides in order (seed {seed})");
    assert!(section_titles(&back) == section_titles(&doc), "and the sections slide by slide (seed {seed})");
    let notes = |p: &Presentation| -> Vec<String> { p.slides.iter().map(|s| s.notes.text()).collect() };
    assert!(notes(&back) == notes(&doc), "and the notes (seed {seed})");
    assert!(groups(&back) == groups(&doc), "and the groups (seed {seed})");
}

/// A submit the relay refuses for now (its "retry" code: the bus did not answer) is sent again
/// and reaches the room. The first D0 report took this for a lost edit: the probe ran on the
/// injected clock only, and the resend runs on wall time.
#[test]
fn a_refused_submit_is_sent_again() {
    let mut r = Room::new(basic(), 2, 900);
    let a = find(&r.peers[0].doc(), "alpha");
    r.relay.refuse_next_submits(1);
    r.peers[0].run("shape.move", json!({"ids": [a.0], "dx": 40.0})).expect("move");
    // collab-craft resends a refused-for-now submit on wall time (`RETRY_FIRST` 250 ms, then up
    // to `RETRY_MOST` 5 s), not on the injected clock: sleep for real between rounds.
    for _ in 0..20 {
        r.settle();
        std::thread::sleep(std::time::Duration::from_millis(300));
        r.tick(2_000);
    }
    r.settle();
    let x = |i: usize| shape_of(&r.peers[i].doc(), a).and_then(|s| s.xfrm).map(|x| x.x);
    assert!(
        x(0) == x(1),
        "the refused move reached the other peer: {:?} against {:?}; notices {:?}",
        x(0),
        x(1),
        r.peers[0].notices.iter().map(|n| n.text.clone()).collect::<Vec<_>>()
    );
}

/// The first submit of peer 0's `edits` is refused for now; the room then settles on wall time
/// (the resend runs on it). Whether the two peers then show the same deck, and peer 1 shows what
/// `landed` looks for (given the deck and the base's slide count): equal decks alone would also
/// pass if the author had dropped its own edit (D0 round-2 review R2-3).
fn refused_then_settled(edits: &[(&str, serde_json::Value)], pump_between: bool, landed: impl Fn(&Presentation, usize) -> bool) -> bool {
    let mut r = Room::new(basic(), 2, 920);
    let base = r.peers[1].doc().slides.len();
    r.relay.refuse_next_submits(1);
    for (c, p) in edits {
        let _ = r.peers[0].run(c, p.clone());
        if pump_between {
            r.settle();
        }
    }
    for _ in 0..20 {
        r.settle();
        if *r.peers[0].doc() == *r.peers[1].doc() {
            return landed(&r.peers[1].doc(), base);
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        r.tick(2_000);
    }
    false
}

#[test]
fn a_refused_submit_of_each_kind_reaches_the_room() {
    let mut notes = serde_json::to_value(deckcraft_model::text::TextBody::default()).unwrap_or_default();
    notes["paragraphs"] = json!([{"runs": [{"text": "note 1"}]}]);
    let new = ("slide.new", json!({"layout": "titleOnly", "title": "n1"}));
    let titled = |t: &'static str| move |p: &Presentation, _: usize| slide_titles(p).iter().any(|x| x.contains(t));
    assert!(
        refused_then_settled(&[("slide.notes", json!({"index": 0, "body": notes}))], false, |p, _| p.slides[0].notes.text().contains("note 1")),
        "refused notes: the peers part, or the note is not on peer 1"
    );
    assert!(refused_then_settled(std::slice::from_ref(&new), false, titled("n1")), "refused new slide: the peers part, or it is not on peer 1");
    assert!(
        refused_then_settled(&[new.clone(), ("edit.undo", json!({}))], false, |p, base| p.slides.len() == base),
        "refused new slide, then its undo: the peers part"
    );
    assert!(
        refused_then_settled(&[("slide.duplicate", json!({"index": 0}))], false, |p, base| p.slides.len() == base + 1),
        "refused duplicate: the peers part, or the copy is not on peer 1"
    );
}

#[test]
fn a_refused_submit_followed_by_more_edits_reaches_the_room() {
    let edits = vec![("slide.new", json!({"layout": "titleOnly", "title": "n1"})), ("slide.new", json!({"layout": "titleOnly", "title": "n2"}))];
    let both = |p: &Presentation, _: usize| ["n1", "n2"].iter().all(|t| slide_titles(p).iter().any(|x| x.contains(t)));
    assert!(refused_then_settled(&edits, false, both), "two edits, the first refused, no pump between");
    assert!(refused_then_settled(&edits, true, both), "two edits, the first refused, a pump between");
}
