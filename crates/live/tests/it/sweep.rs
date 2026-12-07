//! The command sweep (design 12): every command that runs as a step changes a fixture deck in a
//! room of two editors and a saver, and every editor, every replica's rebuild and the saver's
//! deck end equal. The generic difference is total: no step is refused or loses a change.

use deckcraft_engine::Session;
use deckcraft_live::deck_from_state;
use deckcraft_live::gate::STEP;
use deckcraft_live::step::{STEP_FAILED_TEXT, STEP_TOO_LARGE_TEXT};
use deckcraft_model::{Presentation, ShapeId, ShapeKind};
use serde_json::{Value, json};

use crate::support::{Room, add_box, deck_bytes};

const GIF: &str = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

/// The fixture: boxes with animations, a picture, a comment and a guide, a table, a chart, a
/// diagram and two sections, built through registered commands (rule 24).
fn fixture() -> Vec<u8> {
    deck_bytes(|s| {
        let run = |s: &mut Session, id: &str, p: Value| {
            if let Err(e) = s.execute(id, &p) {
                panic!("fixture {id}: {e}");
            }
        };
        add_box(s, "alpha", [60.0, 60.0, 200.0, 80.0]);
        add_box(s, "beta", [320.0, 60.0, 200.0, 80.0]);
        let doc = s.active().expect("doc").doc.clone();
        let (a, b) = (crate::support::find(&doc, "alpha"), crate::support::find(&doc, "beta"));
        run(s, "animation.add", json!({"effect": "fade", "ids": [a.0]}));
        run(s, "animation.add", json!({"effect": "fly", "ids": [b.0]}));
        run(s, "comment.add", json!({"text": "Check this"}));
        run(s, "guide.add", json!({"vertical": true, "pos": 120}));
        run(s, "insert.picture", json!({"data": GIF, "name": "dot.gif", "rect": [600.0, 300.0, 40.0, 40.0]}));
        run(s, "slide.new", json!({"layout": "titleOnly", "title": "Two"}));
        run(s, "insert.table", json!({"rows": 2, "cols": 2}));
        run(s, "slide.new", json!({"layout": "titleOnly", "title": "Three"}));
        run(s, "insert.chart", json!({"type": "column"}));
        run(s, "slide.new", json!({"layout": "blank"}));
        run(s, "insert.smartArt", json!({"kind": "list", "items": ["one", "\ttwo", "three"]}));
        run(s, "slide.go", json!({"index": 0}));
        run(s, "section.add", json!({"name": "Start", "at": 0}));
        run(s, "section.add", json!({"name": "Later", "at": 2}));
    })
}

/// The shape of `kind` (or with text `text`) and its slide index.
fn find_kind(p: &Presentation, want: &dyn Fn(&deckcraft_model::Shape) -> bool) -> Option<(usize, ShapeId)> {
    p.slides.iter().enumerate().find_map(|(i, s)| s.shapes.iter().find(|sh| want(sh)).map(|sh| (i, sh.id)))
}

/// The selections a command is tried under: (name, slide, shapes).
fn contexts(p: &Presentation) -> Vec<(&'static str, usize, Vec<ShapeId>)> {
    let mut out = Vec::new();
    let text = |t: &'static str| move |sh: &deckcraft_model::Shape| sh.text.as_ref().is_some_and(|b| b.text() == t);
    if let Some((i, id)) = find_kind(p, &text("alpha")) {
        out.push(("box", i, vec![id]));
    }
    let kinds: [(&'static str, fn(&ShapeKind) -> bool); 4] = [
        ("table", |k| matches!(k, ShapeKind::Table(_))),
        ("chart", |k| matches!(k, ShapeKind::Chart { .. })),
        ("picture", |k| matches!(k, ShapeKind::Picture { .. })),
        ("diagram", |_| false),
    ];
    for (name, f) in kinds {
        if let Some((i, id)) = find_kind(p, &|sh| f(&sh.kind)) {
            out.push((name, i, vec![id]));
        }
    }
    if let Some((i, id)) = find_kind(p, &|sh| sh.diagram.is_some()) {
        out.push(("diagram", i, vec![id]));
    }
    out.push(("slide", 0, Vec::new()));
    out
}

/// Parameter sets to try for `id`, the most telling first.
fn known(id: &str) -> Vec<Value> {
    let v = match id {
        "animation.add" | "animation.set" => vec![json!({"effect": "fade"})],
        "animation.clear" => vec![json!({"index": 0})],
        "animation.move" => vec![json!({"index": 0, "to": 1})],
        "animation.options" => vec![json!({"textBuild": "byParagraph", "index": 0})],
        "animation.remove" => vec![json!({"index": 0})],
        "animation.timing" => vec![json!({"index": 0, "duration": 900})],
        "chart.data" => vec![json!({"categories": ["a", "b"], "series": [{"name": "S", "values": [1, 2]}]})],
        "chart.options" => vec![json!({"title": "Sales"})],
        "chart.type" => vec![json!({"type": "line"})],
        "comment.add" => vec![json!({"text": "Look"})],
        "comment.delete" => vec![json!({"index": 0})],
        "comment.reply" => vec![json!({"index": 0, "text": "Yes"})],
        "comment.resolve" => vec![json!({"index": 0, "resolved": true})],
        "design.colors" => vec![json!({"colors": {"accent1": "#C00000"}})],
        "design.theme" => vec![json!({"name": "Harbor"})],
        "design.effects" => vec![json!({"name": "soft"})],
        "design.fonts" => vec![json!({"major": "Arial", "minor": "Georgia"})],
        "design.headerFooter" => vec![json!({"footer": true, "footerText": "Draft", "slideNumber": true})],
        "design.slideSize" => vec![json!({"preset": "standard"})],
        "design.variant" => vec![json!({"index": 1})],
        "file.properties" => vec![json!({"title": "Swept"})],
        "font.replace" => vec![json!({"from": "Calibri", "to": "Arial"}), json!({"from": "Aptos", "to": "Arial"})],
        "guide.add" => vec![json!({"vertical": true, "pos": 100})],
        "guide.delete" => vec![json!({"index": 0})],
        "guide.move" => vec![json!({"index": 0, "pos": 50})],
        "handout.placeholders" => vec![json!({"header": false})],
        "notes.placeholders" => vec![json!({"header": false})],
        "insert.audio" | "insert.video" | "insert.picture" => vec![json!({"data": GIF, "name": "dot.gif"})],
        "insert.chart" => vec![json!({"type": "pie"})],
        "insert.icon" => vec![json!({"name": "star"})],
        "insert.photoAlbum" => vec![json!({"pictures": [{"data": GIF, "name": "dot.gif"}]})],
        "insert.photoAlbumEdit" => vec![json!({"pictures": [{"data": GIF, "name": "dot.gif"}], "layout": "2"})],
        "insert.smartArt" => vec![json!({"kind": "cycle", "items": ["a", "b"]})],
        "insert.table" => vec![json!({"rows": 2, "cols": 3})],
        "insert.zoom" => vec![json!({"kind": "slide", "slides": [1]})],
        "master.deleteLayout" => vec![json!({"layout": 3})],
        "master.insertLayout" => vec![json!({"name": "Swept"})],
        "master.insertPlaceholder" => vec![json!({"kind": "text"})],
        "master.placeholders" => vec![json!({"title": false})],
        "master.preserve" => vec![json!({"preserve": true})],
        "master.renameLayout" => vec![json!({"name": "Renamed"})],
        "picture.artisticEffect" => vec![json!({"effect": "artisticPencilGrayscale"})],
        "picture.change" => vec![json!({"data": GIF, "name": "other.gif"})],
        "picture.compress" => vec![json!({"ppi": 96, "all": true})],
        "picture.removeBackground" => vec![json!({"tolerance": 30})],
        "section.add" => vec![json!({"name": "More", "at": 2})],
        "section.move" => vec![json!({"index": 1, "to": 0}), json!({"index": 0, "to": 1})],
        "section.remove" => vec![json!({"index": 0})],
        "section.rename" => vec![json!({"index": 0, "name": "Opening"})],
        "show.customShow" => vec![json!({"name": "Short", "slides": [0, 1]})],
        "show.setup" => vec![json!({"loop": true})],
        "slide.reuse" => vec![],
        "smartArt.addNode" => vec![json!({"text": "three"})],
        "smartArt.colors" => vec![json!({"colors": "colorful"})],
        "smartArt.demote" | "smartArt.promote" | "smartArt.removeNode" => vec![json!({"index": 1}), json!({"index": 2})],
        "smartArt.fromText" => vec![json!({})],
        "smartArt.layout" => vec![json!({"kind": "process"})],
        "smartArt.picture" => vec![json!({"index": 0, "data": GIF})],
        "smartArt.setNodes" => vec![json!({"index": 0, "text": "uno"})],
        "smartArt.style" => vec![json!({"style": "intense"})],
        "table.borders" => vec![json!({"which": "all", "color": "#C00000"})],
        "table.cellAlign" => vec![json!({"anchor": "bottom"})],
        "table.cellFill" => vec![json!({"color": "#C00000"})],
        "table.cellMargins" => vec![json!({"preset": "wide"})],
        "table.columnWidth" => vec![json!({"col": 0, "width": 80})],
        "table.deleteColumn" => vec![json!({"col": 0})],
        "table.deleteRow" => vec![json!({"row": 0})],
        "table.insertColumnLeft" | "table.insertColumnRight" => vec![json!({"col": 0})],
        "table.insertRowAbove" | "table.insertRowBelow" => vec![json!({"row": 0})],
        "table.merge" => vec![json!({"from": [0, 0], "to": [0, 1]})],
        "table.options" => vec![json!({"bandedRows": false, "firstColumn": true})],
        "table.rowHeight" => vec![json!({"row": 0, "height": 60})],
        "table.split" => vec![json!({"cell": [0, 0], "row": 2})],
        "table.style" => vec![json!({"style": "grid"}), json!({"style": "none"}), json!({"style": "light1-accent2"})],
        "transition.sound" => vec![json!({"builtin": "chime"})],
        "view.slideMaster" | "view.notesMaster" | "view.handoutMaster" => vec![json!({})],
        _ => vec![json!({})],
    };
    if v.is_empty() { vec![json!({})] } else { v }
}

/// What one try gave.
enum Tried {
    Converged,
    Unchanged,
}

/// Run `id` with `params` under `ctx` as peer 0 of a fresh room; check the room after.
fn try_one(bytes: &[u8], id: &str, params: &Value, ctx: &(&str, usize, Vec<ShapeId>)) -> Result<Tried, String> {
    let mut r = Room::with_steps(bytes.to_vec(), 2, 11);
    let p0 = &mut r.peers[0];
    let _ = p0.session.execute("slide.go", &json!({"index": ctx.1}));
    if !ctx.2.is_empty() {
        let ids: Vec<u32> = ctx.2.iter().map(|s| s.0).collect();
        let _ = p0.session.execute("edit.select", &json!({"ids": ids}));
    }
    let before = p0.doc();
    let got = p0.run(id, params.clone());
    for _ in 0..6 {
        r.settle();
        r.tick(400);
    }
    r.settle();
    let fail = r.peers[0].notices.iter().find(|n| n.text == STEP_FAILED_TEXT || n.text == STEP_TOO_LARGE_TEXT);
    if let Some(n) = fail {
        return Err(format!("{}: {} (run: {got:?})", ctx.0, n.text));
    }
    let after = r.peers[0].doc();
    if deckcraft_live::extras::deck_differs(&after, &before).is_none() && *after == *before {
        return Ok(Tried::Unchanged);
    }
    for (i, p) in r.peers.iter().enumerate() {
        if let Some(d) = deckcraft_live::extras::deck_differs(&p.doc(), &after) {
            return Err(format!("{}: peer {i} differs: {d}", ctx.0));
        }
        if let Some(d) = deckcraft_live::extras::deck_differs(&p.rebuilt(), &after) {
            return Err(format!("{}: peer {i}'s replica rebuilds another deck: {d}", ctx.0));
        }
    }
    let saver = r.peers.last().ok_or("no saver")?;
    let state = craft_collab::Replica::state(saver.live.replica().ok_or("no replica")?);
    let saved = deck_from_state(saver.live.base(), &state).map_err(|e| e.to_string())?;
    if let Some(d) = deckcraft_live::extras::deck_differs(&saved, &after) {
        return Err(format!("{}: the saver's deck differs: {d}", ctx.0));
    }
    // Through the real writer and reader, as the worker saves it.
    let bytes = deckcraft_engine::cmd::file::save_bytes(&saved, "pptx").map_err(|e| format!("{}: save: {e}", ctx.0))?;
    deckcraft_engine::cmd::file::open_presentation("x.pptx", &bytes).map_err(|e| format!("{}: reopen: {e}", ctx.0))?;
    Ok(Tried::Converged)
}

/// Every step command converges as a step, or changes nothing as tried (pinned, with reasons in
/// REPORT-D1.md). Set `DECKCRAFT_BLESS_SWEEP=1` to rewrite the pinned list after review.
#[test]
fn every_step_command_converges() {
    let bytes = fixture();
    let deck = {
        let mut s = Session::new();
        let i = deckcraft_engine::cmd::file::add_opened(
            &mut s,
            "x.pptx",
            None,
            deckcraft_engine::cmd::file::open_presentation("x.pptx", &bytes).expect("open"),
        );
        s.documents()[i].doc.clone()
    };
    let ctxs = contexts(&deck);
    let mut failures = Vec::new();
    let mut converged = Vec::new();
    let mut unchanged = Vec::new();
    for id in STEP {
        let mut done = None;
        'all: for ctx in &ctxs {
            for p in known(id) {
                match try_one(&bytes, id, &p, ctx) {
                    Ok(Tried::Converged) => {
                        done = Some(Ok(ctx.0));
                        break 'all;
                    }
                    Ok(Tried::Unchanged) => {}
                    Err(e) => {
                        done = Some(Err(e));
                        break 'all;
                    }
                }
            }
        }
        match done {
            Some(Ok(ctx)) => converged.push(format!("{id} ({ctx})")),
            Some(Err(e)) => failures.push(format!("{id}: {e}")),
            None => unchanged.push(*id),
        }
    }
    eprintln!("steps: {} of {} commands changed the fixture and converged; {} unchanged as tried", converged.len(), STEP.len(), unchanged.len());
    eprintln!("converged: {converged:?}");
    eprintln!("unchanged: {unchanged:?}");
    assert!(failures.is_empty(), "{} commands did not converge as steps:\n{}", failures.len(), failures.join("\n"));
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/step-unchanged.txt");
    let now = unchanged.join("\n") + "\n";
    if std::env::var_os("DECKCRAFT_BLESS_SWEEP").is_some() {
        std::fs::write(&path, &now).expect("bless");
    }
    let pinned = std::fs::read_to_string(&path).unwrap_or_default();
    let (was, is): (Vec<&str>, Vec<&str>) = (pinned.lines().collect(), now.lines().collect());
    let joined: Vec<&&str> = is.iter().filter(|c| !was.contains(c)).collect();
    let left: Vec<&&str> = was.iter().filter(|c| !is.contains(c)).collect();
    assert!(joined.is_empty() && left.is_empty(), "the commands the sweep does not reach changed: now unchanged {joined:?}, now reached {left:?}");
}

#[test]
fn no_editing_command_is_greyed_while_the_room_takes_steps() {
    let r = Room::with_steps(fixture(), 2, 12);
    for c in Session::new().commands().iter().filter(|c| !deckcraft_live::gate::OFF.contains(&c.id)) {
        assert!(r.peers[0].live.allows(c.id).is_ok(), "{} is offered while the room takes steps", c.id);
    }
}
