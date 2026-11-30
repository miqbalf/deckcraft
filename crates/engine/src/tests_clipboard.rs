//! Copy and paste through the system clipboard's HTML (W8): other programs' formatting, pictures
//! and lists in; full formatting, pictures and DeckCraft's own objects out. The fixtures and their
//! provenance are in `tests/fixtures/clipboard/`.

use deckcraft_model::style::{ColorBase, Fill};
use deckcraft_model::text::{Bullet, Paragraph, Run, TextBody};
use deckcraft_model::{Shape, ShapeKind};
use serde_json::{Value, json};

use crate::Session;

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/clipboard/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

fn b64(bytes: &[u8]) -> String {
    crate::cmd::base64_encode(bytes)
}

fn shapes(s: &Session) -> Vec<Shape> {
    s.doc().unwrap().current_slide().unwrap().shapes.clone()
}

fn count(s: &Session, f: &dyn Fn(&Shape) -> bool) -> usize {
    let mut n = 0;
    deckcraft_model::walk(&shapes(s), &mut |sh, _| {
        if f(sh) {
            n += 1;
        }
    });
    n
}

fn pictures(s: &Session) -> usize {
    count(s, &|sh| matches!(sh.kind, ShapeKind::Picture { .. }))
}

/// The text of the slide's shape with the most text (the pasted text box).
fn pasted(s: &Session) -> TextBody {
    shapes(s).iter().filter_map(|sh| sh.text.clone()).max_by_key(|t| t.text().len()).expect("a text shape")
}

fn para<'a>(body: &'a TextBody, word: &str) -> &'a Paragraph {
    body.paragraphs
        .iter()
        .find(|p| p.runs.iter().any(|r| r.text.contains(word)))
        .unwrap_or_else(|| panic!("no paragraph with {word:?} in {:?}", body.text()))
}

fn run<'a>(body: &'a TextBody, word: &str) -> &'a Run {
    body.paragraphs
        .iter()
        .flat_map(|p| p.runs.iter())
        .find(|r| r.text.contains(word))
        .unwrap_or_else(|| panic!("no run with {word:?} in {:?}", body.text()))
}

fn rgb(r: &Run) -> Option<(u8, u8, u8)> {
    match &r.props.fill {
        Some(Fill::Solid { color }) => match &color.base {
            ColorBase::Rgb { rgb } => Some((rgb.r, rgb.g, rgb.b)),
            _ => None,
        },
        _ => None,
    }
}

fn bulleted(p: &Paragraph) -> bool {
    matches!(p.props.bullet, Some(Bullet::Char { .. }))
}

fn numbered(p: &Paragraph) -> bool {
    matches!(p.props.bullet, Some(Bullet::AutoNum { .. }))
}

fn paste(s: &mut Session, p: Value) -> Value {
    s.execute("edit.paste", &p).unwrap()
}

#[test]
fn onlyoffice_copy_keeps_fonts_sizes_colours_lists_links_and_its_picture() {
    let mut s = Session::with_new();
    let before = pictures(&s);
    paste(&mut s, json!({"text": fixture("onlyoffice/oo10.0-copy.text_plain.txt"), "html": fixture("onlyoffice/oo10.0-copy.text_html.html")}));
    let body = pasted(&s);
    let courier = run(&body, "Courier");
    assert_eq!(courier.props.font.as_deref(), Some("Courier New"), "{courier:?}");
    assert!(courier.props.size.is_some_and(|z| (z - 14.0).abs() < 0.1), "{courier:?}");
    assert!(rgb(courier).is_some_and(|(r, g, b)| r > 150 && g < 40 && b < 40), "dark red: {courier:?}");
    let georgia = run(&body, "Georgia");
    assert_eq!(georgia.props.font.as_deref(), Some("Georgia"));
    assert!(rgb(georgia).is_some_and(|(r, _, b)| b > r), "blue: {georgia:?}");
    assert_eq!(run(&body, "bold").props.bold, Some(true));
    assert!(body.paragraphs.iter().flat_map(|p| p.runs.iter()).any(|r| r.props.link.is_some()), "the link is kept");
    assert!(bulleted(para(&body, "Bullet one")));
    assert!(para(&body, "Nested bullet").level > para(&body, "Bullet one").level, "nesting is kept");
    assert!(numbered(para(&body, "Number one")));
    assert!(!body.text().contains('\u{f0b7}'), "no Symbol-font bullet characters");
    assert_eq!(pictures(&s), before + 1, "the inline picture becomes a picture on the slide");
}

#[test]
fn google_docs_lists_keep_their_levels_and_kinds() {
    let mut s = Session::with_new();
    paste(&mut s, json!({"html": fixture("google-docs/lists.copy.html")}));
    let body = pasted(&s);
    // "A bulleted list:" before the list is a plain paragraph; its first item says "A bulleted".
    let top = body.paragraphs.iter().find(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>().trim() == "A bulleted").unwrap();
    assert!(bulleted(top));
    assert!(para(&body, "Subitems").level > top.level);
    assert!(para(&body, "Sub-subitems").level > para(&body, "Subitems").level);
    assert!(numbered(para(&body, "But numbered not bulleted")));
    assert!(!bulleted(para(&body, "And a numbered list")) && !numbered(para(&body, "And a numbered list")));
}

#[test]
fn word_list_paragraphs_paste_as_bullets_without_their_labels() {
    let mut s = Session::with_new();
    paste(&mut s, json!({"html": fixture("word/word-bullets.html")}));
    let body = pasted(&s);
    let first = para(&body, "First bullet");
    assert!(bulleted(first), "{first:?}");
    assert!(para(&body, "Nested bullet").level > first.level);
    assert!(!para(&body, "Before list").props.bullet.as_ref().is_some_and(|b| !matches!(b, Bullet::None)));
    for label in ["·", "§", "Version:", "StartHTML"] {
        assert!(!body.text().contains(label), "{label:?} pasted as text: {:?}", body.text());
    }
}

#[test]
fn libreoffice_font_elements_carry_the_formatting() {
    let mut s = Session::with_new();
    let before = pictures(&s);
    paste(&mut s, json!({"html": fixture("libreoffice/lo24.2-convert-embedimages.html")}));
    let body = pasted(&s);
    let courier = run(&body, "Courier");
    assert!(courier.props.font.as_deref().is_some_and(|f| f.contains("Courier")), "{courier:?}");
    assert!(courier.props.size.is_some_and(|z| (z - 14.0).abs() < 0.6), "{courier:?}");
    assert_eq!(pictures(&s), before + 1);
}

#[test]
fn powerpoint_shaped_html_keeps_its_runs_and_takes_its_picture_from_the_files() {
    let mut s = Session::with_new();
    let before = pictures(&s);
    paste(&mut s, json!({"text": "Quarterly results\nUp twelve percent", "html": fixture("own/powerpoint-shaped.html"), "pictures": [b64(&png())]}));
    let body = pasted(&s);
    let q = run(&body, "Quarterly");
    assert_eq!(q.props.bold, Some(true));
    assert_eq!(q.props.font.as_deref(), Some("Segoe UI"));
    assert!(q.props.size.is_some_and(|z| (z - 24.0).abs() < 0.1));
    assert!(rgb(q).is_some_and(|(r, g, _)| r > 150 && g < 40));
    let up = run(&body, "twelve");
    assert_eq!(up.props.italic, Some(true));
    assert!(up.props.underline.is_some());
    assert!(!body.text().contains("Version:"), "{:?}", body.text());
    assert_eq!(pictures(&s), before + 1, "the file: picture is filled from the paste's picture file");
}

#[test]
fn google_slides_shaped_html_keeps_title_look_bullets_and_link() {
    let mut s = Session::with_new();
    paste(&mut s, json!({"text": "Launch plan\nDesign review\nSpec link", "html": fixture("own/google-slides-shaped.html")}));
    let body = pasted(&s);
    let title = run(&body, "Launch");
    assert_eq!(title.props.bold, Some(true));
    assert_eq!(title.props.font.as_deref(), Some("Lato"));
    assert!(title.props.size.is_some_and(|z| (z - 28.0).abs() < 0.1));
    let review = para(&body, "Design review");
    assert!(bulleted(review));
    assert_eq!(run(&body, "Design").props.italic, Some(true));
    assert_ne!(run(&body, "Design").props.bold, Some(true), "the not-bold wrapper is not bold");
    assert!(para(&body, "Spec link").level > review.level);
    assert!(run(&body, "Spec").props.link.is_some());
}

/// A text box with "Big red link" (Georgia 20 pt, red, bold, a link) and a bulleted second line.
fn formatted_box(s: &mut Session) -> u64 {
    let id = s.execute("insert.textBox", &json!({"rect": [50, 50, 400, 100], "text": "Big red link\nPoint one"})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.edit", &json!({"id": id})).unwrap();
    s.execute("text.select", &json!({"anchor": [0, 0], "caret": [0, 12]})).unwrap();
    s.execute("format.font", &json!({"family": "Georgia"})).unwrap();
    s.execute("format.size", &json!({"size": 20})).unwrap();
    s.execute("format.color", &json!({"color": "#FF0000"})).unwrap();
    s.execute("format.bold", &json!({"on": true})).unwrap();
    s.execute("text.select", &json!({"anchor": [0, 8], "caret": [0, 12]})).unwrap();
    s.execute("insert.hyperlink", &json!({"url": "https://example.org/"})).unwrap();
    s.execute("text.select", &json!({"anchor": [1, 0], "caret": [1, 9]})).unwrap();
    s.execute("format.bullets", &json!({"on": true})).unwrap();
    id
}

#[test]
fn copied_text_carries_font_size_colour_bullets_and_links_in_its_html() {
    let mut s = Session::with_new();
    formatted_box(&mut s);
    s.execute("text.selectAll", &json!({})).unwrap();
    let v = s.execute("edit.copy", &json!({})).unwrap();
    let html = v["html"].as_str().unwrap();
    assert!(html.contains("font-family:'Georgia'"), "{html}");
    assert!(html.contains("font-size:20pt"), "{html}");
    assert!(html.contains("#ff0000"), "{html}");
    assert!(html.contains("<b>"), "{html}");
    assert!(html.contains("<a href=\"https://example.org/\""), "{html}");
    assert!(html.contains("<ul") && html.contains("<li"), "{html}");
    // And it reads back with the formatting (another DeckCraft window, through the HTML alone).
    let inner = html.split_once("\">").map(|(_, rest)| rest).unwrap_or(html);
    let mut other = Session::with_new();
    paste(&mut other, json!({"text": v["text"], "html": format!("<p>{inner}</p>")}));
    let body = pasted(&other);
    let big = run(&body, "Big");
    assert_eq!(big.props.font.as_deref(), Some("Georgia"));
    assert!(big.props.size.is_some_and(|z| (z - 20.0).abs() < 0.1));
    assert_eq!(big.props.bold, Some(true));
    assert!(bulleted(para(&body, "Point one")));
}

#[test]
fn copied_shapes_and_pictures_paste_whole_in_another_window() {
    let mut a = Session::with_new();
    let rect = a.execute("shape.insert", &json!({"preset": "rect", "rect": [60, 60, 120, 80], "text": "Box"})).unwrap()["id"].as_u64().unwrap();
    let pic = a.execute("insert.picture", &json!({"name": "p.png", "data": b64(&png()), "rect": [300, 60, 40, 40]})).unwrap()["id"].as_u64().unwrap();
    a.execute("edit.select", &json!({"ids": [rect, pic]})).unwrap();
    let v = a.execute("edit.copy", &json!({})).unwrap();
    let html = v["html"].as_str().unwrap();
    assert!(html.contains("data-deckcraft-clip=\""), "the copy rides in the HTML");
    assert!(html.contains("data:image/png;base64,"), "other programs get the picture as PNG");

    let mut b = Session::with_new();
    let (shapes_before, pics_before) = (shapes(&b).len(), pictures(&b));
    paste(&mut b, json!({"text": v["text"], "html": html}));
    assert_eq!(shapes(&b).len(), shapes_before + 2);
    assert_eq!(pictures(&b), pics_before + 1);
    let pasted_rect = shapes(&b).into_iter().find(|sh| sh.text.as_ref().is_some_and(|t| t.text() == "Box")).expect("the rectangle");
    assert!(pasted_rect.geom.preset_name() == Some("rect"), "{:?}", pasted_rect.kind);
    let doc = &b.doc().unwrap().doc;
    let media_ok = shapes(&b).iter().any(|sh| match &sh.kind {
        ShapeKind::Picture { fill } => doc.media(fill.media).is_some_and(|m| !m.data.is_empty()),
        _ => false,
    });
    assert!(media_ok, "the picture's bytes came along");
}

#[test]
fn slides_copied_in_one_window_paste_as_slides_in_another() {
    let mut a = Session::with_new();
    a.execute("slide.new", &json!({})).unwrap();
    a.execute("edit.selectAll", &json!({"scope": "slides"})).unwrap();
    let v = a.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
    let mut b = Session::with_new();
    let before = b.doc().unwrap().doc.slides.len();
    paste(&mut b, json!({"text": v["text"], "html": v["html"]}));
    assert_eq!(b.doc().unwrap().doc.slides.len(), before + 2);
}

#[test]
fn pasting_this_windows_copy_again_keeps_moving_it_down() {
    let mut s = Session::with_new();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [60, 60, 120, 80]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let v = s.execute("edit.copy", &json!({})).unwrap();
    let ys = |s: &Session| shapes(s).iter().filter_map(|sh| sh.xfrm.map(|x| x.y)).fold(f64::MIN, f64::max);
    paste(&mut s, json!({"text": v["text"], "html": v["html"]}));
    let first = ys(&s);
    paste(&mut s, json!({"text": v["text"], "html": v["html"]}));
    assert!(ys(&s) > first, "the second paste lands further down");
}

#[test]
fn a_lone_picture_copies_as_png_too() {
    let mut s = Session::with_new();
    let jpeg = {
        let img = image::RgbImage::from_pixel(8, 8, image::Rgb([0, 0, 255]));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg).unwrap();
        out
    };
    let id = s.execute("insert.picture", &json!({"name": "p.jpg", "data": b64(&jpeg)})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let v = s.execute("edit.copy", &json!({})).unwrap();
    let png = crate::cmd::base64_decode(v["png"].as_str().expect("png")).unwrap();
    assert!(png.starts_with(b"\x89PNG"), "a JPEG goes out as PNG");
    assert!(v["html"].as_str().unwrap().contains("src=\"data:image/png;base64,"));
}

#[test]
fn a_screenshot_paste_is_a_picture_and_one_undo_step() {
    let mut s = Session::with_new();
    let before = pictures(&s);
    paste(&mut s, json!({"pictures": [b64(&png())]}));
    assert_eq!(pictures(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pictures(&s), before);
}

#[test]
fn text_and_a_picture_in_one_paste_keep_both_in_one_undo_step() {
    let mut s = Session::with_new();
    let (n, pics) = (shapes(&s).len(), pictures(&s));
    paste(&mut s, json!({"text": "caption", "pictures": [b64(&png())]}));
    assert_eq!(pictures(&s), pics + 1);
    assert!(shapes(&s).iter().any(|sh| sh.text.as_ref().is_some_and(|t| t.text() == "caption")));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(shapes(&s).len(), n, "one undo takes the whole paste back");
}

#[test]
fn a_browsers_copy_image_pastes_the_picture_not_its_address() {
    let mut s = Session::with_new();
    let (n, pics) = (shapes(&s).len(), pictures(&s));
    let url = "https://example.org/a.png";
    paste(&mut s, json!({"text": url, "html": format!("<img src=\"{url}\">"), "pictures": [b64(&png())]}));
    assert_eq!(pictures(&s), pics + 1);
    assert_eq!(shapes(&s).len(), n + 1, "no text box with the address");
}

#[test]
fn a_live_paste_leaves_out_pictures_and_says_so() {
    let mut a = Session::with_new();
    let rect = a.execute("shape.insert", &json!({"preset": "rect", "rect": [60, 60, 120, 80], "text": "Box"})).unwrap()["id"].as_u64().unwrap();
    let pic = a.execute("insert.picture", &json!({"name": "p.png", "data": b64(&png())})).unwrap()["id"].as_u64().unwrap();
    a.execute("edit.select", &json!({"ids": [rect, pic]})).unwrap();
    let v = a.execute("edit.copy", &json!({})).unwrap();
    let mut b = Session::with_new();
    let (n, media) = (shapes(&b).len(), b.doc().unwrap().doc.media.len());
    let r = paste(&mut b, json!({"text": v["text"], "html": v["html"], "shareable": true}));
    assert_eq!(shapes(&b).len(), n + 1, "the rectangle only");
    assert_eq!(b.doc().unwrap().doc.media.len(), media, "no media added");
    assert!(r["notice"].as_str().is_some_and(|t| t.contains("picture")), "{r}");

    let r = paste(
        &mut b,
        json!({"text": "words", "html": "<p><b>words</b><img src=\"data:image/png;base64,{}\"></p>".replace("{}", &b64(&png())), "shareable": true}),
    );
    assert!(r["notice"].as_str().is_some_and(|t| t.contains("picture")), "{r}");
    assert_eq!(b.doc().unwrap().doc.media.len(), media);
}

#[test]
fn an_html_table_pastes_as_a_table() {
    let mut s = Session::with_new();
    let tables = |s: &Session| count(s, &|sh| matches!(sh.kind, ShapeKind::Table(_)));
    let before = tables(&s);
    paste(&mut s, json!({"text": "A1\tB1\nA2\tB2", "html": "<table><tr><td><b>A1</b></td><td>B1</td></tr><tr><td>A2</td><td>B2</td></tr></table>"}));
    assert_eq!(tables(&s), before + 1);
}
