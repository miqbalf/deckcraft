//! Edit menu: undo/redo, clipboard, duplicate, delete, select all.

use std::collections::HashMap;
use std::sync::Arc;

use deckcraft_model::text::TextBody;
use deckcraft_model::{MediaId, Presentation, Shape, ShapeId, Slide, SlideId};
use serde_json::{Value, json};

use super::{
    CommandSpec, NO_ID_SPACE, bad, base64_encode, bool_or, can_redo, can_undo, cmd, has_doc, has_selection, has_slide, id_param, ids_param, ok,
    richclip, str_param, targets, xfrm_of,
};
use crate::{HistoryEntry, Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "edit.undo", "Undo", ["Edit"], Some("Cmd+Z"), "{}", can_undo, undo),
        cmd!(noundo "edit.redo", "Redo", ["Edit"], Some("Cmd+Y"), "{}", can_redo, redo),
        cmd!("edit.cut", "Cut", ["Home", "Clipboard"], Some("Cmd+X"), "{scope?: slides} → {text, html, png?}", has_doc, cut),
        cmd!(noundo "edit.copy", "Copy", ["Home", "Clipboard"], Some("Cmd+C"), "{scope?: slides} → {text, html, png?}", has_doc, copy),
        cmd!(
            "edit.paste",
            "Paste",
            ["Home", "Clipboard"],
            Some("Cmd+V"),
            "{text?: plain text to paste, html?: the clipboard's HTML (another app's, or a DeckCraft copy), pictures?: [base64] the paste's picture files, shareable?: leave out what live editing can't share} → {notice?}",
            has_doc,
            paste
        ),
        cmd!(
            "edit.pasteSpecial",
            "Paste Special",
            ["Home", "Clipboard"],
            None,
            "{as: destinationTheme|keepSource|picture|text} — Use Destination Theme, Keep Source Formatting, Picture (PNG), Keep Text Only",
            has_doc,
            paste_special
        ),
        cmd!("edit.pasteText", "Paste and Match Formatting", ["Edit"], Some("Cmd+Shift+V"), "{text?}", has_doc, paste_text),
        cmd!("edit.duplicate", "Duplicate", ["Edit"], Some("Cmd+D"), "{ids?}", has_selection, duplicate),
        cmd!("edit.delete", "Delete", ["Edit"], Some("Delete"), "{ids?, scope?: slides}", has_doc, delete),
        cmd!(noundo "edit.selectAll", "Select All", ["Edit"], Some("Cmd+A"), "{scope?: slides}", has_slide, select_all),
        cmd!(noundo "edit.deselect", "Deselect", [], Some("Escape"), "{}", has_doc, deselect),
        cmd!(noundo "edit.select", "Select Objects", [], None, "{ids: [id], add?: bool, toggle?: bool}", has_slide, select),
    ]
}

fn restore(s: &mut Session, redo: bool) -> Result<Value> {
    // A live presentation's undo belongs to the live layer (H3): each person undoes their own
    // edits. The snapshots are left alone, and nothing is reported as a local edit.
    let uid = s.doc()?.uid;
    if let Some(taken) = s.live_undo(uid, redo) {
        return Ok(json!({"live": true, "taken": taken}));
    }
    let vertex_kind = s.tool.vertex_kind.clone();
    let st = s.doc_mut()?;
    let (from, to) = if redo { (&mut st.history.redo, &mut st.history.undo) } else { (&mut st.history.undo, &mut st.history.redo) };
    let Some(e) = from.pop() else { return ok() };
    to.push(HistoryEntry { label: e.label.clone(), doc: st.doc.clone(), selection: st.selection.clone(), vertex_kind });
    st.doc = e.doc;
    st.selection = e.selection;
    st.interaction = None;
    // A later shape can get an undone copy's id: Duplicate starts over with the usual offset.
    st.last_duplicate = None;
    st.revision += 1;
    // The point type Edit Points remembered with the restored document: handle drags follow it.
    s.tool.vertex_kind = e.vertex_kind;
    Ok(json!({"label": e.label}))
}

fn undo(s: &mut Session, _p: &Value) -> Result<Value> {
    restore(s, false)
}
fn redo(s: &mut Session, _p: &Value) -> Result<Value> {
    restore(s, true)
}

fn slides_scope(s: &Session, p: &Value) -> bool {
    str_param(p, "scope") == Some("slides")
        || s.active().is_some_and(|d| d.selection.shapes.is_empty() && d.selection.text.is_none() && !d.selection.slides.is_empty())
}

fn copy_inner(s: &mut Session, p: &Value) -> Result<String> {
    let st = s.doc()?;
    // Text selection.
    if let Some(t) = &st.selection.text {
        if t.is_range() {
            let body = super::text::body_of(st, t).cloned().unwrap_or_default();
            let (a, b) = t.ordered();
            let plain = deckcraft_model::edit::text_range(&body, a, b);
            let sliced = deckcraft_model::edit::slice(&body, a, b);
            s.clipboard = crate::Clipboard { text: Some(sliced), plain: plain.clone(), ..Default::default() };
            return Ok(plain);
        }
        return Ok(String::new());
    }
    if slides_scope(s, p) {
        let ids: Vec<SlideId> =
            if st.selection.slides.is_empty() { st.current_slide().map(|x| vec![x.id]).unwrap_or_default() } else { st.selection.slides.clone() };
        let slides: Vec<Slide> = ids.iter().filter_map(|id| st.doc.slide(*id).cloned()).collect();
        let mut mids = vec![];
        for sl in &slides {
            mids.extend(crate::media_refs::slide_media(sl));
        }
        let media = st.doc.media.iter().filter(|m| mids.contains(&m.id)).cloned().collect();
        let plain = slides.iter().map(|x| x.title()).collect::<Vec<_>>().join("\n");
        s.clipboard = crate::Clipboard { slides, media, plain: plain.clone(), ..Default::default() };
        return Ok(plain);
    }
    // Selected table cells copy as their text: a tab between cells and a paragraph per row.
    if let Some(plain) = super::table::selected_cells_text(st).filter(|_| p.get("id").is_none() && p.get("ids").is_none()) {
        s.clipboard = crate::Clipboard { text: Some(TextBody::from_text(&plain)), plain: plain.clone(), ..Default::default() };
        return Ok(plain);
    }
    let mut shapes: Vec<Shape> = st
        .selection
        .shapes
        .iter()
        .filter_map(|id| {
            st.shape(*id).cloned().map(|mut sh| {
                if sh.xfrm.is_none() {
                    sh.xfrm = Some(xfrm_of(&st.doc, &st.selection, &sh));
                }
                sh
            })
        })
        .collect();
    // A shape in a group is copied with the box it is drawn in, so it pastes where it was seen.
    for sh in &mut shapes {
        if let Some(x) = sh.xfrm.and_then(|x| box_on_slide(&st.doc, &st.selection, st.shapes(), sh.id, &x)) {
            sh.xfrm = Some(x);
        }
    }
    // Copying is the last chance to read what a placeholder inherits: a cut removes it, and the
    // paste can be in another deck. Slide Master view pastes the originals instead.
    let placeholders: Vec<Shape> = shapes.iter().filter(|x| x.ph.is_some()).cloned().collect();
    detach_on_slide(&st.doc, &st.selection, &mut shapes);
    let mids = crate::media_refs::shapes_media(&shapes);
    let media = st.doc.media.iter().filter(|m| mids.contains(&m.id)).cloned().collect();
    let plain = shapes.iter().filter_map(|x| x.text.as_ref().map(|t| t.text())).collect::<Vec<_>>().join("\n");
    // The theme of what is being edited: a slide's or layout's colour map, else the master's.
    let source_theme = super::text::ctx_for(&st.doc, &st.selection).map(|ctx| crate::SourceTheme {
        colors: ctx.master.theme.colors.clone(),
        color_map: ctx.color_map.clone(),
        fonts: ctx.master.theme.fonts.clone(),
    });
    s.clipboard = crate::Clipboard { shapes, placeholders, media, plain: plain.clone(), source_theme, ..Default::default() };
    Ok(plain)
}

/// On a slide, a copy of a placeholder is a regular shape: give `shapes` the look they inherit
/// there. In Slide Master view a copy stays a placeholder, so this changes nothing.
pub(crate) fn detach_on_slide(doc: &deckcraft_model::Presentation, sel: &crate::Selection, shapes: &mut [Shape]) {
    if sel.target == crate::Target::Slides
        && let Some(ctx) = super::text::ctx_for(doc, sel)
    {
        shapes.iter_mut().for_each(|sh| deckcraft_model::resolve::detach_placeholder(&ctx, sh));
    }
}

/// Where shape `id` is drawn on the slide when it is inside a group: `x`, its box in its group's
/// space, mapped out through each group around it, as Ungroup places a freed shape. `None` for a
/// shape on the top level or not found. A turned shape in a group stretched more one way than the
/// other is drawn skewed, which a box cannot hold, so it gets the unskewed box Ungroup gives it.
fn box_on_slide(
    doc: &deckcraft_model::Presentation,
    sel: &crate::Selection,
    shapes: &[Shape],
    id: ShapeId,
    x: &deckcraft_geom::Xfrm,
) -> Option<deckcraft_geom::Xfrm> {
    fn rec(
        doc: &deckcraft_model::Presentation,
        sel: &crate::Selection,
        shapes: &[Shape],
        id: ShapeId,
        x: &deckcraft_geom::Xfrm,
        depth: usize,
    ) -> Option<deckcraft_geom::Xfrm> {
        if depth > 64 {
            return None;
        }
        shapes.iter().find_map(|sh| {
            let deckcraft_model::ShapeKind::Group { children, child } = &sh.kind else {
                return None;
            };
            let inner = if children.iter().any(|c| c.id == id) { *x } else { rec(doc, sel, children, id, x, depth + 1)? };
            Some(super::arrange::child_to_parent(&xfrm_of(doc, sel, sh), child, &inner))
        })
    }
    rec(doc, sel, shapes, id, x, 0)
}

fn copying_caret(s: &Session) -> bool {
    s.active().is_some_and(|d| d.selection.text.as_ref().is_some_and(|t| !t.is_range()))
}

fn copy(s: &mut Session, p: &Value) -> Result<Value> {
    // A caret copies nothing; the previous clipboard must not leak into this answer.
    let caret = copying_caret(s);
    let t = copy_inner(s, p)?;
    if caret {
        return Ok(json!({"text": t, "html": ""}));
    }
    Ok(copied(s, t))
}

/// The answer of a copy or cut: its text, its HTML for other programs (with this copy inside it
/// for other DeckCraft windows) and, for a lone picture, the picture as PNG.
fn copied(s: &mut Session, text: String) -> Value {
    s.clipboard.mark = new_mark();
    let (html, png) = copied_html(s);
    let mut v = json!({"text": text, "html": html});
    if let Some(png) = png {
        v["png"] = json!(base64_encode(&png));
    }
    v
}

/// A fresh mark for a copy: unique in this process, and unlikely in another.
fn new_mark() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COPIES: AtomicU64 = AtomicU64::new(0);
    let n = COPIES.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{n:x}", now_nanos())
}

#[cfg(not(target_arch = "wasm32"))]
fn now_nanos() -> u128 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    t ^ (u128::from(std::process::id()) << 96)
}

#[cfg(target_arch = "wasm32")]
fn now_nanos() -> u128 {
    (js_sys::Date::now() * 1e6) as u128 ^ (js_sys::Math::random() * 1e15) as u128
}

/// HTML for what was just copied, and the picture as PNG when the copy is one picture.
fn copied_html(s: &Session) -> (String, Option<Vec<u8>>) {
    let Ok(st) = s.doc() else { return (String::new(), None) };
    let clip = &s.clipboard;
    let ctx = super::text::ctx_for(&st.doc, &st.selection);
    let mut inner = String::new();
    let mut png = None;
    if let Some(body) = &clip.text {
        // Selected text: its look as it shows in its shape.
        let shape = st.selection.text.as_ref().filter(|t| !t.notes && t.cell.is_none()).and_then(|t| st.shape(t.shape));
        let body = match (&ctx, shape) {
            (Some(ctx), Some(sh)) => richclip::resolved(ctx, sh, body),
            _ => body.clone(),
        };
        inner = richclip::body_to_html(&body);
    } else if !clip.slides.is_empty() {
        for sl in &clip.slides {
            let ctx = deckcraft_model::resolve::Ctx::for_slide(&st.doc, sl);
            shapes_html(ctx.as_ref(), &sl.shapes, &clip.media, &mut inner, 0);
        }
    } else {
        shapes_html(ctx.as_ref(), &clip.shapes, &clip.media, &mut inner, 0);
        if let [one] = clip.shapes.as_slice()
            && let deckcraft_model::ShapeKind::Picture { fill } = &one.kind
        {
            png = clip.media.iter().find(|m| m.id == fill.media).and_then(|m| richclip::picture_png(&m.data));
        }
    }
    let payload = richclip::pack(clip);
    if inner.is_empty() && payload.is_none() {
        return (String::new(), png);
    }
    (richclip::wrap(&inner, payload.as_deref()), png)
}

/// HTML for copied shapes: their text, pictures (PNG) and tables, groups opened.
fn shapes_html(ctx: Option<&deckcraft_model::resolve::Ctx>, shapes: &[Shape], media: &[deckcraft_model::MediaItem], out: &mut String, depth: usize) {
    if depth > 64 || out.len() > richclip::MAX_HTML {
        return;
    }
    for sh in shapes {
        match &sh.kind {
            deckcraft_model::ShapeKind::Picture { fill } => {
                if let Some(png) = media.iter().find(|m| m.id == fill.media).and_then(|m| richclip::picture_png(&m.data)) {
                    let (w, h) = sh.xfrm.map(|x| (x.w, x.h)).unwrap_or((0.0, 0.0));
                    out.push_str(&format!("<p style=\"margin:0\">{}</p>", richclip::img_html(&png, w, h, &sh.name)));
                }
            }
            deckcraft_model::ShapeKind::Group { children, .. } => shapes_html(ctx, children, media, out, depth + 1),
            deckcraft_model::ShapeKind::Table(t) => {
                out.push_str("<table style=\"border-collapse:collapse\">");
                for row in &t.rows {
                    out.push_str("<tr>");
                    for cell in &row.cells {
                        if cell.h_merge || cell.v_merge {
                            continue;
                        }
                        let span = if cell.grid_span > 1 { format!(" colspan=\"{}\"", cell.grid_span) } else { String::new() };
                        out.push_str(&format!("<td{span} style=\"border:1px solid #808080;padding:4px;vertical-align:top\">"));
                        out.push_str(&richclip::body_to_html(&cell.text));
                        out.push_str("</td>");
                    }
                    out.push_str("</tr>");
                }
                out.push_str("</table>");
            }
            _ => {}
        }
        if let Some(t) = &sh.text
            && !t.text().trim().is_empty()
        {
            let body = match ctx {
                Some(ctx) => richclip::resolved(ctx, sh, t),
                None => t.clone(),
            };
            out.push_str(&richclip::body_to_html(&body));
        }
    }
}

fn cut(s: &mut Session, p: &Value) -> Result<Value> {
    let caret = copying_caret(s);
    let t = copy_inner(s, p)?;
    if caret {
        // Nothing is selected, so there is nothing to cut; `delete` would remove the next character.
        return Ok(json!({"text": t, "html": ""}));
    }
    let v = copied(s, t);
    delete(s, p)?;
    Ok(v)
}

/// Give pasted shapes fresh ids (groups included) and return the old-to-new map. Connector ends
/// attached to a shape that was copied too follow its copy; ends attached to a shape outside the
/// copied set are detached (the connector keeps its geometry), so a copy never stays glued to
/// the original or to an unrelated shape that happens to share an id in another deck.
pub(crate) fn reid(cmd: &str, doc: &mut deckcraft_model::Presentation, shapes: &mut [Shape]) -> Result<HashMap<ShapeId, ShapeId>> {
    fn rec(
        cmd: &str,
        doc: &mut deckcraft_model::Presentation,
        shapes: &mut [Shape],
        map: &mut HashMap<ShapeId, ShapeId>,
        depth: usize,
    ) -> Result<()> {
        if depth > 64 {
            return Ok(());
        }
        for s in shapes {
            let id = ShapeId(doc.alloc_id().ok_or_else(|| bad(cmd, NO_ID_SPACE))?);
            map.insert(s.id, id);
            s.id = id;
            if let Some(ch) = s.children_mut() {
                rec(cmd, doc, ch, map, depth + 1)?;
            }
        }
        Ok(())
    }
    let mut map = HashMap::new();
    rec(cmd, doc, shapes, &mut map, 0)?;
    walk_mut(shapes, &mut |s| {
        if let deckcraft_model::ShapeKind::Connector { start, end } = &mut s.kind {
            for e in [start, end] {
                *e = e.and_then(|(id, site)| map.get(&id).map(|n| (*n, site)));
            }
        }
    });
    Ok(map)
}

/// Point copied animations at the copies: targets and triggers in `map` follow it; an animation
/// whose target wasn't copied is dropped, and a trigger that wasn't copied is cleared.
pub(crate) fn remap_animations(anims: &mut Vec<deckcraft_model::Animation>, map: &HashMap<ShapeId, ShapeId>) {
    anims.retain_mut(|a| {
        let Some(n) = map.get(&a.shape) else { return false };
        a.shape = *n;
        a.trigger = a.trigger.and_then(|t| map.get(&t).copied());
        true
    });
}

/// Visit every shape mutably, depth-first (groups included, depth-bounded like `walk`).
fn walk_mut(shapes: &mut [Shape], f: &mut dyn FnMut(&mut Shape)) {
    fn rec(shapes: &mut [Shape], f: &mut dyn FnMut(&mut Shape), depth: usize) {
        if depth > 64 {
            return;
        }
        for s in shapes {
            f(s);
            if let Some(ch) = s.children_mut() {
                rec(ch, f, depth + 1);
            }
        }
    }
    rec(shapes, f, 0);
}

/// Rewrite a media id the clipboard used (`map`: clipboard id to destination id).
fn remap_media(map: &HashMap<MediaId, MediaId>) -> impl FnMut(&mut MediaId) + '_ {
    move |id: &mut MediaId| {
        if let Some(n) = map.get(id) {
            *id = *n;
        }
    }
}

/// Add the clipboard's media to `doc` and return the ids that changed: an id already used in
/// `doc` by other bytes (another deck) gets a fresh id, and the pasted shapes must use it.
fn bring_media(cmd: &str, doc: &mut deckcraft_model::Presentation, media: &[deckcraft_model::MediaItem]) -> Result<HashMap<MediaId, MediaId>> {
    let mut map = HashMap::new();
    for m in media {
        match doc.media(m.id) {
            None => {
                // Keeps the foreign id, so later ids must start past it.
                doc.media.push(m.clone());
                doc.note_id(m.id.0);
            }
            Some(x) if x.data == m.data => {}
            Some(_) => {
                let id = doc.add_media(&m.name, &m.content_type, m.data.as_ref().clone()).ok_or_else(|| bad(cmd, NO_ID_SPACE))?;
                map.insert(m.id, id);
            }
        }
    }
    Ok(map)
}

fn paste(s: &mut Session, p: &Value) -> Result<Value> {
    let shareable = super::bool_param(p, "shareable").unwrap_or(false);
    let html = str_param(p, "html").filter(|h| !h.trim().is_empty());
    let files: Vec<Vec<u8>> = p
        .get("pictures")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).filter_map(super::base64_decode).take(richclip::MAX_PICTURES).collect())
        .unwrap_or_default();
    // DeckCraft's own copy, from this window or another: pasted whole. Another copy replaces the
    // clipboard; this one keeps counting its pastes (each lands further down and right).
    if let Some(h) = html
        && let Some(clip) = richclip::unpack(h)
    {
        if clip.mark.is_empty() || clip.mark != s.clipboard.mark {
            s.clipboard = clip;
        }
        return paste_own(s, shareable);
    }
    let text = str_param(p, "text").filter(|t| !t.is_empty());
    // External text (from the system clipboard) wins when it differs from ours; HTML or picture
    // files without text are external too.
    let external = match text {
        Some(t) => t != s.clipboard.plain,
        None => html.is_some() || !files.is_empty(),
    };
    if !external {
        return paste_own(s, shareable);
    }
    let t = text.unwrap_or("");
    let mut im = html.and_then(|h| richclip::import_html(h, &files)).unwrap_or_default();
    let words_agree = im.body.as_ref().is_some_and(|b| t.trim().is_empty() || richclip::same_words(&b.text(), t));
    if !words_agree {
        // HTML that says something else than the text (stale, or a picture's address): the text,
        // plus the pictures the paste brought.
        let only_names_picture = im.body.is_none() && (t.trim().is_empty() || names_a_picture(t));
        let picture_only = only_names_picture && !(im.pictures.is_empty() && files.is_empty());
        im.body = (!picture_only && !t.trim().is_empty()).then(|| TextBody::from_text(t));
        im.tables.clear();
        im.loose = true;
        if im.pictures.is_empty() {
            im.pictures = files.iter().map(|f| richclip::PastedPicture { data: Arc::new(f.clone()), w: 0.0, h: 0.0 }).collect();
        }
        if im.body.is_some() && html.is_none() {
            // Plain text: typed in with the formatting at the caret.
            let pictures = std::mem::take(&mut im.pictures);
            let r = paste_plain(s, t)?;
            return paste_pictures_after(s, r, &pictures, shareable);
        }
    }
    paste_imported(s, im, shareable)
}

/// Whether pasted text only names a picture: its web or file address (a browser's Copy Image).
fn names_a_picture(t: &str) -> bool {
    let first = t.trim();
    let l = first.to_ascii_lowercase();
    ["http://", "https://", "file://", "data:image/"].iter().any(|p| l.starts_with(p)) && !first.contains(char::is_whitespace)
}

/// What a paste left out, and why.
#[derive(Default)]
struct Dropped {
    pictures: usize,
    media: usize,
    tables: usize,
    charts: usize,
    other: usize,
}

/// Said when pictures can't go where the text is pasted.
pub const PICTURES_IN_TEXT: &str =
    "The pictures in the paste were left out: pictures can't go inside text. Click the slide outside the text and paste again.";
/// Said when a live paste leaves out what the room doesn't share yet: `{items}`.
pub const LIVE_LEFT_OUT: &str = "Pasted without {items}: they can't be added while editing live yet.";
/// The parts [`LIVE_LEFT_OUT`] names.
pub const LIVE_LEFT_OUT_ITEMS: &[&str] = &["the pictures", "the video and audio", "the tables", "the charts", "other objects"];
/// Said when a live paste brings tables as text.
pub const LIVE_TABLES_AS_TEXT: &str = "Tables were pasted as text: tables can't be added while editing live yet.";

impl Dropped {
    fn items(&self) -> String {
        let mut v = Vec::new();
        for (n, what) in [
            (self.pictures, "the pictures"),
            (self.media, "the video and audio"),
            (self.tables, "the tables"),
            (self.charts, "the charts"),
            (self.other, "other objects"),
        ] {
            if n > 0 {
                v.push(what);
            }
        }
        v.join(", ")
    }

    /// The notice for a live paste, if anything was left out.
    fn live_notice(&self) -> Option<String> {
        let items = self.items();
        (!items.is_empty()).then(|| LIVE_LEFT_OUT.replace("{items}", &items))
    }
}

/// Add `notice` to a paste's answer.
fn with_notice(mut v: Value, notice: Option<String>) -> Value {
    if let Some(n) = notice {
        if !v.is_object() {
            v = json!({});
        }
        v["notice"] = json!(n);
    }
    v
}

/// Paste the session's clipboard (this window's copy, or one a DeckCraft copy brought in).
/// `shareable` leaves out what live editing can't share and says so.
fn paste_own(s: &mut Session, shareable: bool) -> Result<Value> {
    if !shareable {
        return paste_clipboard(s);
    }
    let saved = s.clipboard.clone();
    let mut d = Dropped::default();
    live_filter(&mut s.clipboard, &mut d);
    let r = paste_clipboard(s);
    let pastes = s.clipboard.pastes;
    s.clipboard = saved;
    s.clipboard.pastes = pastes;
    Ok(with_notice(r?, d.live_notice()))
}

/// Leave out of `clip` what live editing can't share yet (deckcraft-live's net): pictures, video,
/// audio, tables, charts, ink, 3-D models and kept objects, picture fills, and slides' kept
/// data. Counted in `d`.
fn live_filter(clip: &mut crate::Clipboard, d: &mut Dropped) {
    fn shapes(v: &mut Vec<Shape>, d: &mut Dropped, depth: usize) {
        v.retain_mut(|sh| {
            if depth < 64
                && let Some(ch) = sh.children_mut()
            {
                shapes(ch, d, depth + 1);
            }
            let keep = match &sh.kind {
                deckcraft_model::ShapeKind::Picture { .. } => {
                    d.pictures += 1;
                    false
                }
                deckcraft_model::ShapeKind::Media(_) => {
                    d.media += 1;
                    false
                }
                deckcraft_model::ShapeKind::Table(_) => {
                    d.tables += 1;
                    false
                }
                deckcraft_model::ShapeKind::Chart(_) => {
                    d.charts += 1;
                    false
                }
                k if !richclip::shareable_kind(k) => {
                    d.other += 1;
                    false
                }
                deckcraft_model::ShapeKind::Group { children, .. } => !children.is_empty(),
                _ => true,
            };
            if keep && !crate::media_refs::shapes_media(std::slice::from_ref(sh)).is_empty() {
                // A shape filled with a picture, or with a picture bullet.
                d.pictures += 1;
                return false;
            }
            keep
        });
    }
    shapes(&mut clip.shapes, d, 0);
    shapes(&mut clip.placeholders, d, 0);
    for sl in &mut clip.slides {
        shapes(&mut sl.shapes, d, 0);
        // Slides with animations or comments stay as they are: the live session refuses them
        // and says why (Ruling D15).
        sl.tags.clear();
        sl.raw_ext = None;
        if !crate::media_refs::slide_media(sl).is_empty() {
            // A picture background (or a picture in the notes).
            sl.background = None;
            if !crate::media_refs::slide_media(sl).is_empty() {
                sl.notes = TextBody::default();
            }
            d.pictures += 1;
        }
    }
    clip.media.clear();
}

/// Paste HTML another program wrote: its text (into the text being edited, or a new text box),
/// its tables (as tables on the slide) and its pictures (as pictures on the slide).
fn paste_imported(s: &mut Session, im: richclip::Imported, shareable: bool) -> Result<Value> {
    let editing = s.doc()?.selection.text.is_some();
    let mut d = Dropped::default();
    let mut notice = None;
    let mut r = json!({});
    let as_tables = !editing && !shareable && !im.tables.is_empty() && !im.loose;
    if as_tables {
        r = paste_tables(s, &im.tables)?;
    } else if let Some(body) = &im.body {
        if shareable && !im.tables.is_empty() {
            notice = Some(LIVE_TABLES_AS_TEXT.to_string());
        }
        r = if editing { super::text::paste_body(s, body)? } else { paste_external_body(s, body)? };
    }
    if !im.pictures.is_empty() {
        if editing {
            notice = Some(PICTURES_IN_TEXT.to_string());
        } else if shareable {
            d.pictures += im.pictures.len();
            notice = d.live_notice();
        } else {
            r = insert_pictures(s, &im.pictures)?;
        }
    }
    Ok(with_notice(r, notice))
}

/// After a plain-text paste, the paste's pictures.
fn paste_pictures_after(s: &mut Session, r: Value, pictures: &[richclip::PastedPicture], shareable: bool) -> Result<Value> {
    if pictures.is_empty() {
        return Ok(r);
    }
    if s.doc()?.selection.text.is_some() {
        return Ok(with_notice(r, Some(PICTURES_IN_TEXT.to_string())));
    }
    if shareable {
        let d = Dropped { pictures: pictures.len(), ..Default::default() };
        return Ok(with_notice(r, d.live_notice()));
    }
    insert_pictures(s, pictures)
}

/// Pasted pictures on the current slide, each at its size (fitted inside the slide), centred, the
/// later ones a little down and right.
fn insert_pictures(s: &mut Session, pictures: &[richclip::PastedPicture]) -> Result<Value> {
    let size = s.doc()?.doc.slide_size;
    let mut ids = Vec::new();
    for (k, pic) in pictures.iter().enumerate() {
        let mut params = json!({"name": "Pasted image.png", "data": base64_encode(&pic.data)});
        if pic.w > 0.0 && pic.h > 0.0 {
            let fit = (size.width * 0.9 / pic.w).min(size.height * 0.9 / pic.h).min(1.0);
            let (w, h) = (pic.w * fit, pic.h * fit);
            let off = 12.0 * k as f64;
            params["rect"] = json!([((size.width - w) / 2.0 + off).max(0.0), ((size.height - h) / 2.0 + off).max(0.0), w, h]);
        }
        let v = s.execute("insert.picture", &params)?;
        if let Some(id) = v.get("id") {
            ids.push(id.clone());
        }
    }
    Ok(json!({"ids": ids}))
}

/// Pasted tables as tables on the slide, their cells keeping the text's formatting.
fn paste_tables(s: &mut Session, tables: &[Vec<Vec<TextBody>>]) -> Result<Value> {
    let mut ids = Vec::new();
    for rows in tables.iter().take(8) {
        let nrows = rows.len().clamp(1, 75);
        let ncols = rows.iter().map(Vec::len).max().unwrap_or(1).clamp(1, 75);
        let v = s.execute("insert.table", &json!({"rows": nrows, "cols": ncols}))?;
        let id = v.get("id").and_then(Value::as_u64).and_then(|i| u32::try_from(i).ok()).ok_or_else(|| bad("edit.paste", "no table"))?;
        s.edit(|doc, sel| {
            let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("edit.paste", "no slide"))?;
            if let Some(sh) = deckcraft_model::find_shape_mut(list, ShapeId(id))
                && let deckcraft_model::ShapeKind::Table(t) = &mut sh.kind
            {
                for (r, row) in rows.iter().enumerate().take(nrows) {
                    for (c, body) in row.iter().enumerate().take(ncols) {
                        if let Some(cell) = t.cell_mut(r, c) {
                            cell.text = body.clone();
                        }
                    }
                }
            }
            Ok(json!({}))
        })?;
        ids.push(id);
    }
    Ok(json!({"ids": ids}))
}

/// Paste the session's clipboard as it is.
fn paste_clipboard(s: &mut Session) -> Result<Value> {
    let editing = s.doc()?.selection.text.is_some();
    if editing {
        if let Some(body) = s.clipboard.text.clone() {
            return super::text::paste_body(s, &body);
        }
        let plain = s.clipboard.plain.clone();
        return paste_plain(s, &plain);
    }
    let clip = s.clipboard.clone();
    if !clip.slides.is_empty() {
        let at = s.doc()?.selection.slide + 1;
        return s.edit(|doc, sel| {
            let media = bring_media("edit.paste", doc, &clip.media)?;
            let mut new_ids = vec![];
            for (k, sl) in clip.slides.iter().enumerate() {
                let mut sl = sl.clone();
                sl.id = SlideId(doc.alloc_id().ok_or_else(|| bad("edit.paste", NO_ID_SPACE))?);
                let map = reid("edit.paste", doc, &mut sl.shapes)?;
                remap_animations(&mut sl.animations, &map);
                crate::media_refs::visit_mut::slide(&mut sl, &mut remap_media(&media));
                if doc.layout(sl.layout).is_none() {
                    sl.layout = doc.masters.first().and_then(|m| m.layouts.first()).map(|l| l.id).unwrap_or_default();
                }
                new_ids.push(sl.id);
                let i = (at + k).min(doc.slides.len());
                doc.slides.insert(i, Arc::new(sl));
            }
            sel.slide = (at + new_ids.len()).saturating_sub(1).min(doc.slides.len().saturating_sub(1));
            sel.slides = new_ids.clone();
            sel.shapes.clear();
            Ok(json!({"slides": new_ids.len()}))
        });
    }
    if !clip.shapes.is_empty() {
        s.clipboard.pastes += 1;
        let off = s.prefs.duplicate_offset * s.clipboard.pastes as f64;
        // Pasting on another slide keeps the position; on the same slide it offsets.
        let same_slide = s.doc().ok().is_some_and(|d| clip.shapes.iter().any(|c| d.shape(c.id).is_some()));
        let off = if same_slide { off } else { 0.0 };
        return s.edit(|doc, sel| {
            let media = bring_media("edit.paste", doc, &clip.media)?;
            let mut shapes = clip.shapes.clone();
            if sel.target != crate::Target::Slides {
                for sh in &mut shapes {
                    if let Some(original) = clip.placeholders.iter().find(|p| p.id == sh.id) {
                        sh.clone_from(original);
                    }
                }
            }
            reid("edit.paste", doc, &mut shapes)?;
            crate::media_refs::visit_mut::shapes(&mut shapes, &mut remap_media(&media));
            let (mut taken, mut count) = super::current_names(doc, sel);
            for sh in &mut shapes {
                // Only a name already on the slide is changed (two shapes with one name are what the
                // issue is about); otherwise it stays, as Morph pairs shapes across slides by name.
                if taken.contains(&sh.name)
                    && let Some((base, n)) = sh.name.rsplit_once(' ')
                    && !n.is_empty()
                    && n.bytes().all(|b| b.is_ascii_digit())
                {
                    sh.name = super::insert::first_free_name(base, &taken, count);
                }
                deckcraft_model::walk(std::slice::from_ref(sh), &mut |m, _| {
                    taken.insert(m.name.clone());
                    count += 1;
                });
                if let Some(x) = sh.xfrm.as_mut() {
                    x.x += off;
                    x.y += off;
                }
                // A placeholder pasted on a slide becomes a regular shape. One copied from a slide
                // already has its look; see `copy_inner`.
                if sh.ph.is_some() && sel.target == crate::Target::Slides {
                    sh.ph = None;
                }
            }
            let ids: Vec<ShapeId> = shapes.iter().map(|x| x.id).collect();
            let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("edit.paste", "no slide"))?;
            list.extend(shapes);
            sel.shapes = ids.clone();
            sel.text = None;
            Ok(json!({"ids": ids}))
        });
    }
    if let Some(body) = &clip.text
        && !body.text().is_empty()
    {
        return paste_external_body(s, body);
    }
    if !clip.plain.is_empty() {
        let t = clip.plain.clone();
        return paste_plain(s, &t);
    }
    ok()
}

fn paste_external_body(s: &mut Session, body: &TextBody) -> Result<Value> {
    if s.doc()?.selection.text.is_some() {
        return super::text::paste_body(s, body);
    }
    let plain = body.text();
    let st = s.doc()?;
    let size = st.doc.slide_size;
    let rect = [size.width * 0.25, size.height * 0.4, size.width * 0.5, 40.0];
    let made = s.execute("insert.textBox", &json!({"rect": rect, "text": plain}))?;
    let raw = made.get("id").and_then(Value::as_u64).ok_or_else(|| bad("edit.paste", "no text box"))?;
    let id = u32::try_from(raw).map_err(|_| bad("edit.paste", "no text box"))?;
    let body = body.clone();
    s.edit(|doc, sel| {
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("edit.paste", "no slide"))?;
        let sh = deckcraft_model::find_shape_mut(list, ShapeId(id)).ok_or_else(|| bad("edit.paste", "no text box"))?;
        if let Some(t) = sh.text.as_mut() {
            let (wrap, autofit) = (t.body.wrap, t.body.autofit);
            *t = body.clone();
            // A new text box has no list style: a pasted bullet hangs as a text box's bullets do.
            for para in &mut t.paragraphs {
                if para.props.bullet.as_ref().is_some_and(|b| !matches!(b, deckcraft_model::text::Bullet::None)) && para.props.margin_left.is_none() {
                    para.props.margin_left = Some(22.5 + 36.0 * f64::from(para.level));
                    para.props.indent.get_or_insert(-22.5);
                }
            }
            t.body.wrap = wrap;
            t.body.autofit = autofit;
        }
        sel.shapes = vec![ShapeId(id)];
        sel.text = None;
        Ok(json!({"id": id}))
    })
}

fn paste_plain(s: &mut Session, text: &str) -> Result<Value> {
    if s.doc()?.selection.text.is_some() {
        return super::text::insert_text(s, text, None);
    }
    // No text box being edited: a new text box with the text.
    let st = s.doc()?;
    let size = st.doc.slide_size;
    let rect = [size.width * 0.25, size.height * 0.4, size.width * 0.5, 40.0];
    s.execute("insert.textBox", &json!({"rect": rect, "text": text}))
}

fn paste_special(s: &mut Session, p: &Value) -> Result<Value> {
    let shared = json!({"shareable": super::bool_param(p, "shareable").unwrap_or(false)});
    match str_param(p, "as").unwrap_or("destinationTheme") {
        "destinationTheme" | "useDestinationTheme" => paste(s, &shared),
        "text" | "keepTextOnly" => paste_text(s, &json!({})),
        "keepSource" | "keepSourceFormatting" => {
            let saved = s.clipboard.clone();
            if let Some(theme) = &saved.source_theme {
                bake_theme(&mut s.clipboard.shapes, theme);
                bake_theme(&mut s.clipboard.placeholders, theme);
            }
            let r = paste(s, &shared);
            let pastes = s.clipboard.pastes;
            s.clipboard = saved;
            s.clipboard.pastes = pastes;
            r
        }
        "picture" => paste_picture(s),
        other => Err(bad("edit.pasteSpecial", format!("unknown `as`: {other} (destinationTheme, keepSource, picture, text)"))),
    }
}

/// Replace theme colours and theme fonts with the values they have in `scheme` / `fonts`, so the
/// shapes keep their look under another theme.
pub(crate) fn bake_theme(shapes: &mut [Shape], theme: &crate::SourceTheme) {
    fn rec(v: &mut Value, theme: &crate::SourceTheme, depth: usize) {
        if depth > 256 {
            return;
        }
        match v {
            Value::Object(o) => {
                if o.get("kind").and_then(Value::as_str) == Some("scheme")
                    && let Some(slot) = o.get("slot").and_then(|x| serde_json::from_value::<deckcraft_color::SchemeSlot>(x.clone()).ok())
                    && slot != deckcraft_color::SchemeSlot::PhClr
                    && let Ok(rgb) = serde_json::to_value(theme.colors.get(deckcraft_model::map_slot(&theme.color_map, slot)))
                {
                    o.clear();
                    o.insert("kind".into(), json!("rgb"));
                    o.insert("rgb".into(), rgb);
                    return;
                }
                for x in o.values_mut() {
                    rec(x, theme, depth + 1);
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| rec(x, theme, depth + 1)),
            Value::String(t) if t.starts_with('+') => {
                let set = match t.get(1..3) {
                    Some("mj") => &theme.fonts.major,
                    Some("mn") => &theme.fonts.minor,
                    _ => return,
                };
                let face = match t.get(3..) {
                    Some("-lt") => &set.latin,
                    Some("-ea") => &set.ea,
                    Some("-cs") => &set.cs,
                    _ => return,
                };
                if !face.is_empty() {
                    *t = face.clone();
                }
            }
            _ => {}
        }
    }
    for sh in shapes.iter_mut() {
        let Ok(mut v) = serde_json::to_value(&*sh) else { continue };
        rec(&mut v, theme, 0);
        if let Ok(baked) = serde_json::from_value::<Shape>(v) {
            *sh = baked;
        }
    }
}

/// Paste Special › Picture: the copied shapes drawn into one PNG picture.
fn paste_picture(s: &mut Session) -> Result<Value> {
    let mut clip = s.clipboard.clone();
    if clip.shapes.is_empty() {
        return Err(bad("edit.pasteSpecial", "copy shapes first to paste them as a picture"));
    }
    if let Some(theme) = &clip.source_theme {
        bake_theme(&mut clip.shapes, theme);
    }
    let st = s.doc()?;
    let mut doc = (*st.doc).clone();
    let media = bring_media("edit.pasteSpecial", &mut doc, &clip.media)?;
    crate::media_refs::visit_mut::shapes(&mut clip.shapes, &mut remap_media(&media));
    let mut slide = st.current_slide().cloned().ok_or_else(|| bad("edit.pasteSpecial", "no slide"))?;
    let xs: Vec<deckcraft_geom::Xfrm> = clip.shapes.iter().filter_map(|x| x.xfrm).collect();
    let b = super::arrange::union_bounds(&xs).ok_or_else(|| bad("edit.pasteSpecial", "nothing to draw"))?;
    let gx = deckcraft_geom::Xfrm::new(b.x0, b.y0, b.width(), b.height());
    let gid = ShapeId(u32::MAX - 1);
    let one = if clip.shapes.len() == 1 {
        let mut sh = clip.shapes[0].clone();
        sh.id = gid;
        sh
    } else {
        Shape { id: gid, xfrm: Some(gx), kind: deckcraft_model::ShapeKind::Group { children: clip.shapes.clone(), child: gx }, ..Default::default() }
    };
    slide.shapes = vec![one];
    const SCALE: f64 = 2.0;
    let img = deckcraft_render::render_shape(&doc, &slide, gid, SCALE).ok_or_else(|| bad("edit.pasteSpecial", "the shapes could not be drawn"))?;
    // render_shape draws the bounds plus an 8 pt margin (room for shadows and outlines).
    let (w, h) = (img.width as f64 / SCALE, img.height as f64 / SCALE);
    let same_slide = clip.shapes.iter().any(|c| st.shape(c.id).is_some());
    let off = if same_slide { s.prefs.duplicate_offset } else { 0.0 };
    let png = img.to_png();
    s.execute("insert.picture", &json!({"data": base64_encode(&png), "name": "Picture.png", "rect": [b.x0 - 8.0 + off, b.y0 - 8.0 + off, w, h]}))
}

fn paste_text(s: &mut Session, p: &Value) -> Result<Value> {
    let t = str_param(p, "text").map(String::from).unwrap_or_else(|| s.clipboard.plain.clone());
    paste_plain(s, &t)
}

/// Duplicate gives a copy the next automatic name ("Rectangle 4" after "Rectangle 1"), as
/// PowerPoint does, and keeps a name the user chose. PowerPoint tells the two apart by comparing
/// the number with the shape's id; ids here are numbered across the deck, so any "{kind} {n}"
/// counts as automatic.
fn rename_automatic(sh: &mut Shape, taken: &mut std::collections::HashSet<String>, count: usize) {
    let base = if sh.is_group() { "Group".to_string() } else { super::insert::auto_name_base(sh) };
    let n = sh.name.strip_prefix(&base).and_then(|r| r.strip_prefix(' '));
    if n.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
        sh.name = super::insert::first_free_name(&base, taken, count);
        taken.insert(sh.name.clone());
    }
}

fn duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = targets(s, p)?;
    let off = s.prefs.duplicate_offset;
    let last = s.doc()?.last_duplicate.clone();
    let (new_ids, made) = s.edit(|doc, sel| {
        let list = super::current_shapes(doc, sel).cloned().unwrap_or_default();
        let mut copies: Vec<Shape> = list.iter().filter(|x| ids.contains(&x.id)).cloned().collect();
        // A shape inside a group is copied into that group, with the map from the group's space onto
        // the slide so that its copy is offset on the slide as a top-level copy is.
        let top = copies.len();
        let mut to_slide = vec![None; top];
        for id in grouped_targets(&list, &ids) {
            if let Some((m, a)) = crate::connect::locate(doc, sel, &list, id) {
                copies.push(m.clone());
                to_slide.push(Some(a));
            }
        }
        let sources: Vec<ShapeId> = copies.iter().map(|c| c.id).collect();
        let boxes: Vec<_> = copies.iter().map(|c| xfrm_of(doc, sel, c)).collect();
        detach_on_slide(doc, sel, &mut copies);
        // Duplicating the copies of the last Duplicate again repeats how far they were moved
        // since (#966); anything else gets the usual offset.
        let (dx, dy) = last
            .filter(|(slide, target, pairs)| {
                *slide == sel.slide && *target == sel.target && pairs.len() == sources.len() && pairs.iter().all(|(_, c)| sources.contains(c))
            })
            .and_then(|(_, _, pairs)| {
                let (src, copy) = pairs.first()?;
                // Measured on the slide, so the copy of a shape in a group repeats its drawn move.
                let (a, to_a) = crate::connect::locate(doc, sel, &list, *src)?;
                let (b, to_b) = crate::connect::locate(doc, sel, &list, *copy)?;
                let (a, b) = (xfrm_of(doc, sel, a), xfrm_of(doc, sel, b));
                let d = to_b * deckcraft_geom::Point::new(b.x, b.y) - to_a * deckcraft_geom::Point::new(a.x, a.y);
                (d.x.is_finite() && d.y.is_finite()).then_some((d.x, d.y))
            })
            .unwrap_or((off, off));
        reid("edit.duplicate", doc, &mut copies)?;
        // Every name on the slide, group members included, so a copy never repeats one.
        let mut taken = std::collections::HashSet::new();
        let mut count = 0;
        deckcraft_model::walk(&list, &mut |sh, _| {
            taken.insert(sh.name.clone());
            count += 1;
        });
        walk_mut(&mut copies, &mut |c| {
            rename_automatic(c, &mut taken, count);
            count += 1;
        });
        for ((c, b), to) in copies.iter_mut().zip(boxes).zip(&to_slide) {
            let (dx, dy) = to.map_or((dx, dy), |a| offset_in(a, dx, dy));
            let mut x = b;
            x.x += dx;
            x.y += dy;
            c.xfrm = Some(x);
            if sel.target == crate::Target::Slides {
                c.ph = None;
            }
        }
        let new_ids: Vec<ShapeId> = copies.iter().map(|c| c.id).collect();
        let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad("edit.duplicate", "no slide"))?;
        let mut copies = copies.into_iter();
        shapes.extend(copies.by_ref().take(top));
        // A member's copy goes last among its group's children, as a top-level copy goes last on the slide.
        for (c, src) in copies.zip(sources.iter().skip(top)) {
            deckcraft_model::sibling_list_mut(shapes, *src).ok_or_else(|| bad("edit.duplicate", "no such shape"))?.push(c);
        }
        sel.shapes = new_ids.clone();
        let made = (sel.slide, sel.target, sources.into_iter().zip(new_ids.iter().copied()).collect());
        Ok((new_ids, made))
    })?;
    s.doc_mut()?.last_duplicate = Some(made);
    Ok(json!({"ids": new_ids}))
}

/// The shapes in `ids` that are inside groups, in drawing order, without those in a group that is
/// in `ids` too: they are copied along with it.
fn grouped_targets(list: &[Shape], ids: &[ShapeId]) -> Vec<ShapeId> {
    fn rec(shapes: &[Shape], ids: &[ShapeId], nested: bool, out: &mut Vec<ShapeId>, depth: usize) {
        if depth > 64 {
            return;
        }
        for sh in shapes {
            if !ids.contains(&sh.id) {
                rec(sh.children(), ids, true, out, depth + 1);
            } else if nested {
                out.push(sh.id);
            }
        }
    }
    let mut out = vec![];
    rec(list, ids, false, &mut out, 0);
    out
}

/// The offset in the space `to_slide` maps onto the slide that moves a shape by (`dx`, `dy`) on
/// the slide. A group with no width or height draws nothing, and the offset stays as it is.
fn offset_in(to_slide: deckcraft_geom::Affine, dx: f64, dy: f64) -> (f64, f64) {
    let back = to_slide.inverse();
    let v = back * deckcraft_geom::Point::new(dx, dy) - back * deckcraft_geom::Point::ZERO;
    if v.x.is_finite() && v.y.is_finite() { (v.x, v.y) } else { (dx, dy) }
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    if s.doc()?.selection.text.is_some() && ids_param(p, "ids").is_none() {
        return super::text::delete_dir(s, "forward");
    }
    if slides_scope(s, p) && ids_param(p, "ids").is_none() {
        return s.execute("slide.delete", &json!({}));
    }
    // With table cells selected, Delete clears their text and keeps the table, as in PowerPoint.
    let sel = &s.doc()?.selection;
    if ids_param(p, "ids").is_none() && p.get("id").is_none() && sel.cells.is_some_and(|c| sel.shapes == [c.0]) {
        return super::table::clear_selected_cells(s);
    }
    let ids = targets(s, p)?;
    if ids.is_empty() {
        return ok();
    }
    s.edit(|doc, sel| {
        let gone = if sel.target == crate::Target::Slides {
            if doc.slides.get(sel.slide).is_none() {
                return Err(bad("edit.delete", "no slide"));
            }
            delete_shapes_in(doc, sel.slide, &ids)
        } else {
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad("edit.delete", "no slide"))?;
            remove_gone(shapes, &ids)
        };
        sel.shapes.retain(|i| !ids.contains(i));
        sel.text = None;
        Ok(json!({"deleted": gone.len()}))
    })
}

/// Delete shapes `ids` from slide `slide` as `edit.delete` does, for a local delete and for one
/// made by someone else (live co-editing). Empty groups go too; animations of a gone shape go and
/// effects it triggered fall back to the main sequence; connector ends glued to a gone shape come
/// loose where they are; groups refit around what is left. Returns every id that is gone: the
/// given ones that were there, their group descendants and emptied groups. Nothing changes for a
/// slide index that has no slide.
pub fn delete_shapes_in(doc: &mut Presentation, slide: usize, ids: &[ShapeId]) -> Vec<ShapeId> {
    let old = doc.clone();
    let Some(sl) = doc.slides.get_mut(slide) else { return Vec::new() };
    let sl = Arc::make_mut(sl);
    let gone = remove_gone(&mut sl.shapes, ids);
    let hit = |id: &ShapeId| ids.contains(id) || gone.contains(id);
    sl.animations.retain(|a| !hit(&a.shape));
    // Effects triggered by a deleted shape fall back to the main sequence.
    for a in sl.animations.iter_mut().filter(|a| a.trigger.is_some_and(|t| hit(&t))) {
        a.trigger = None;
    }
    super::arrange::refit_groups(&old, doc);
    // Ends glued to a gone shape come loose where they are: rerouting does that for the slide's
    // own connectors, the walk after it for connectors inside groups.
    let at = crate::Selection { slide, ..Default::default() };
    crate::connect::reroute(doc, &at);
    let glued_to_gone = |e: &Option<(ShapeId, u32)>| e.is_some_and(|(id, _)| gone.contains(&id));
    let mut loose = false;
    if let Some(sl) = doc.slides.get(slide) {
        deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
            if let deckcraft_model::ShapeKind::Connector { start, end } = &sh.kind {
                loose |= glued_to_gone(start) || glued_to_gone(end);
            }
        });
    }
    if loose && let Some(sl) = doc.slides.get_mut(slide) {
        walk_mut(&mut Arc::make_mut(sl).shapes, &mut |sh| {
            if let deckcraft_model::ShapeKind::Connector { start, end } = &mut sh.kind {
                for e in [start, end] {
                    if glued_to_gone(e) {
                        *e = None;
                    }
                }
            }
        });
    }
    gone
}

/// Remove `ids` from a shape tree (see [`remove_shapes`]) and return every id that is gone.
fn remove_gone(shapes: &mut Vec<Shape>, ids: &[ShapeId]) -> Vec<ShapeId> {
    let mut before = Vec::new();
    deckcraft_model::walk(shapes, &mut |s, _| before.push(s.id));
    remove_shapes(shapes, ids);
    let mut left = std::collections::HashSet::new();
    deckcraft_model::walk(shapes, &mut |s, _| {
        left.insert(s.id);
    });
    before.into_iter().filter(|i| !left.contains(i)).collect()
}

/// Remove shapes by id anywhere in the tree; a group this removal empties goes too (and so on
/// up). A group that was empty before stays: a file can carry one, and deleting something else on
/// the slide is no reason to drop it.
pub(crate) fn remove_shapes(shapes: &mut Vec<Shape>, ids: &[ShapeId]) -> usize {
    let before = count(shapes);
    fn rec(v: &mut Vec<Shape>, ids: &[ShapeId], depth: usize) {
        v.retain(|s| !ids.contains(&s.id));
        if depth > 64 {
            return;
        }
        let mut emptied = Vec::new();
        for s in v.iter_mut() {
            if let Some(ch) = s.children_mut() {
                let had = !ch.is_empty();
                rec(ch, ids, depth + 1);
                if had && ch.is_empty() {
                    emptied.push(s.id);
                }
            }
        }
        v.retain(|s| !emptied.contains(&s.id));
    }
    rec(shapes, ids, 0);
    before.saturating_sub(count(shapes))
}

fn count(v: &[Shape]) -> usize {
    let mut n = 0;
    deckcraft_model::walk(v, &mut |_, _| n += 1);
    n
}

fn select_all(s: &mut Session, p: &Value) -> Result<Value> {
    match p.get("scope") {
        None | Some(Value::Null) => {}
        Some(Value::String(v)) if v == "slides" => return select_all_slides(s),
        Some(_) => return Err(bad("edit.selectAll", "scope must be \"slides\"")),
    }
    if s.doc()?.selection.text.is_some() {
        return s.execute("text.selectAll", &json!({}));
    }
    s.select(|_, sel| {
        sel.text = None;
    })?;
    let ids: Vec<ShapeId> = s.doc()?.shapes().iter().filter(|x| !x.hidden && !x.locked).map(|x| x.id).collect();
    s.select(|_, sel| sel.shapes = ids.clone())?;
    Ok(json!({"ids": ids}))
}

/// Thumbnail-pane / sorter select all: every slide, hidden ones included. The current
/// slide stays where it is (the canvas must not jump), so this is not `slide.selectSlides`.
fn select_all_slides(s: &mut Session) -> Result<Value> {
    if s.doc()?.selection.target != crate::Target::Slides {
        return Err(bad("edit.selectAll", "the slide list is not shown while editing a master"));
    }
    let ids: Vec<SlideId> = s.doc()?.doc.slides.iter().map(|x| x.id).collect();
    s.select(|_, sel| {
        sel.slides = ids.clone();
        sel.shapes.clear();
        sel.text = None;
        sel.cells = None;
    })?;
    Ok(json!({"selected": ids}))
}

fn deselect(s: &mut Session, _p: &Value) -> Result<Value> {
    s.painter = None;
    s.anim_painter = None;
    s.select(|_, sel| {
        if let Some(t) = sel.text.take() {
            // Esc while editing text selects the shape.
            if !t.notes {
                sel.shapes = vec![t.shape];
            }
        } else {
            sel.shapes.clear();
            sel.cells = None;
        }
    })?;
    ok()
}

fn select(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = match ids_param(p, "ids") {
        Some(v) => v,
        None => id_param(p, "id", "edit.select")?.map(|i| vec![i]).unwrap_or_default(),
    };
    let add = bool_or(p, "add", false);
    let toggle = bool_or(p, "toggle", false);
    let valid: Vec<ShapeId> = ids.into_iter().filter(|i| s.active().is_some_and(|d| d.shape(*i).is_some())).collect();
    s.select(|_, sel| {
        sel.text = None;
        sel.cells = None;
        if toggle {
            for i in &valid {
                if let Some(k) = sel.shapes.iter().position(|x| x == i) {
                    sel.shapes.remove(k);
                } else {
                    sel.shapes.push(*i);
                }
            }
        } else if add {
            for i in &valid {
                if !sel.shapes.contains(i) {
                    sel.shapes.push(*i);
                }
            }
        } else {
            sel.shapes = valid.clone();
        }
    })?;
    Ok(json!({"selected": s.doc()?.selection.shapes}))
}
