//! Rich text, pictures and DeckCraft objects on the system clipboard, as HTML (W8).
//!
//! Copy writes one HTML fragment that every editor reads: paragraphs and bullets as `<p>` and
//! `<ul>`/`<ol>`, each run's font, size, colour, highlight, bold, italic, underline, strike,
//! superscript and link, and pictures as PNG `data:` URIs. Around it sits a `<div>` whose
//! [`CLIP_ATTR`] attribute carries the copied shapes, slides and text in DeckCraft's own model
//! (JSON, deflated, base64), so a paste in another DeckCraft window or tab gets them back whole.
//! Custom clipboard types don't survive browsers and the system clipboard; an attribute inside
//! `text/html` does (CP-W0 §2, ONLYOFFICE's `docData` does the same).
//!
//! Paste reads other programs' HTML with craft-html (Word's CF_HTML and `mso-list` paragraphs,
//! Google Docs and Slides spans, ONLYOFFICE, LibreOffice `<font>`), into a text body, tables and
//! pictures. A hostile fragment is capped, never executed.

use std::sync::Arc;

use craft_flow::{FBlock, Fmt, Inline, Kind, Para};
use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::style::{ColorBase, ColorRef, Fill};
use deckcraft_model::text::{Action, Align, Bullet, Hyperlink, Paragraph, Run, RunKind, RunProps, Strike, TextBody};
use deckcraft_model::{MediaItem, Shape, ShapeKind, Slide};
use serde::{Deserialize, Serialize};

use super::{base64_decode, base64_encode};

/// Largest HTML read on paste (pictures ride inside it as `data:` URIs).
pub const MAX_HTML: usize = 64 << 20;
/// Largest text part of the copied HTML: beyond it the copy carries no formatting.
const MAX_TEXT_HTML: usize = 4 << 20;
/// Largest DeckCraft payload put in the copied HTML (base64): a bigger copy pastes through the
/// HTML alone in another window, and whole within this one.
const MAX_PAYLOAD: usize = 48 << 20;
/// Largest payload unpacked on paste.
const MAX_UNPACKED: usize = 256 << 20;
/// Pictures larger than this many pixels go out without their PNG.
const MAX_PNG_PIXELS: u64 = 40_000_000;
/// Longest side of a picture written as PNG.
const MAX_PNG_SIDE: u32 = 8192;
const MAX_PARAS: usize = 2_000;
const MAX_RUNS: usize = 10_000;
/// Most pictures one paste inserts.
pub const MAX_PICTURES: usize = 20;

/// The attribute that carries DeckCraft's own copy inside `text/html`.
pub const CLIP_ATTR: &str = "data-deckcraft-clip";
/// The payload format's version prefix.
const WIRE_PREFIX: &str = "dc1.";

// ---------------------------------------------------------------------------------------------
// Copy: text bodies as HTML
// ---------------------------------------------------------------------------------------------

/// `body` with every run's and paragraph's look as it shows in `shape` (placeholder, master and
/// theme resolved): a theme font becomes its face, a scheme colour its RGB, an inherited size and
/// bullet are written down. Other programs know nothing of the theme, so the copy carries these.
pub fn resolved(ctx: &Ctx, shape: &Shape, body: &TextBody) -> TextBody {
    let mut out = body.clone();
    for (p, src) in out.paragraphs.iter_mut().zip(&body.paragraphs) {
        p.props = resolve::para(ctx, shape, src);
        for r in &mut p.runs {
            let eff = resolve::run(ctx, shape, src, &r.props);
            r.props = resolved_run(ctx, eff);
        }
    }
    out
}

fn resolved_run(ctx: &Ctx, eff: RunProps) -> RunProps {
    let mut np = eff.clone();
    np.font = Some(resolve::font_family(ctx, &eff)).filter(|f| !f.is_empty());
    np.fill = Some(Fill::Solid { color: ColorRef::rgb(resolve::text_color(ctx, &eff)) });
    np.highlight = eff.highlight.as_ref().map(|c| ColorRef::rgb(ctx.color(c, None)));
    np
}

/// HTML for `body`: paragraphs and lists with each run's formatting written out. A body too big
/// for [`MAX_TEXT_HTML`] goes out as its plain paragraphs, or as "" when even those don't fit (a
/// cut-off prefix would paste as if it were the whole text).
pub fn body_to_html(body: &TextBody) -> String {
    let mut w = HtmlWriter::new(MAX_TEXT_HTML);
    if w.body(body, true) {
        return w.out;
    }
    let mut w = HtmlWriter::new(MAX_TEXT_HTML);
    if w.body(body, false) { w.out } else { String::new() }
}

/// Writes HTML up to a size limit.
struct HtmlWriter {
    out: String,
    limit: usize,
    /// The open lists, outermost first: `ul` or `ol`.
    lists: Vec<&'static str>,
}

impl HtmlWriter {
    fn new(limit: usize) -> Self {
        HtmlWriter { out: String::new(), limit, lists: Vec::new() }
    }

    fn push(&mut self, s: &str) -> bool {
        if self.out.len().saturating_add(s.len()) > self.limit {
            return false;
        }
        self.out.push_str(s);
        true
    }

    fn text(&mut self, s: &str) -> bool {
        self.push(&esc(s))
    }

    /// The paragraphs of `body`; `formatted` false writes the words only. `false` when the limit
    /// was reached.
    fn body(&mut self, body: &TextBody, formatted: bool) -> bool {
        for p in &body.paragraphs {
            if !self.paragraph(p, formatted) {
                return false;
            }
        }
        self.close_lists(0)
    }

    fn close_lists(&mut self, depth: usize) -> bool {
        while self.lists.len() > depth {
            let tag = self.lists.pop().unwrap_or("ul");
            if !self.push(&format!("</li></{tag}>")) {
                return false;
            }
        }
        true
    }

    fn paragraph(&mut self, p: &Paragraph, formatted: bool) -> bool {
        let list = if formatted { list_tag(p) } else { None };
        let mut style = String::new();
        if formatted && let Some(a) = p.props.align.and_then(align_css) {
            style.push_str(&format!("text-align:{a};"));
        }
        let ok = match list {
            Some((tag, kind)) => {
                let depth = usize::from(p.level.min(8)) + 1;
                if !self.close_lists(depth) {
                    return false;
                }
                if self.lists.len() == depth {
                    if self.lists.last() == Some(&tag) {
                        if !self.push("</li>") {
                            return false;
                        }
                    } else if !self.close_lists(depth - 1) {
                        return false;
                    }
                }
                while self.lists.len() < depth {
                    let start = match (&p.props.bullet, self.lists.len() + 1 == depth) {
                        (Some(Bullet::AutoNum { start_at, .. }), true) if *start_at > 1 => format!(" start=\"{start_at}\""),
                        _ => String::new(),
                    };
                    if !self.push(&format!("<{tag}{start} style=\"margin-top:0;margin-bottom:0\">")) {
                        return false;
                    }
                    self.lists.push(tag);
                }
                self.push(&format!("<li style=\"list-style-type:{kind};{style}\">"))
            }
            None => self.close_lists(0) && self.push(&format!("<p style=\"margin:0;{style}\">")),
        };
        if !ok {
            return false;
        }
        if p.runs.is_empty() || p.runs.iter().all(|r| r.text.is_empty() && matches!(r.kind, RunKind::Text)) {
            // An empty paragraph keeps its line.
            if !self.push("<br>") {
                return false;
            }
        }
        for r in &p.runs {
            if !self.run(r, formatted) {
                return false;
            }
        }
        if list.is_none() { self.push("</p>") } else { true }
    }

    fn run(&mut self, r: &Run, formatted: bool) -> bool {
        if matches!(r.kind, RunKind::Break) {
            return self.push("<br>");
        }
        if r.text.is_empty() {
            return true;
        }
        if !formatted {
            return self.text(&r.text);
        }
        let (open, close) = run_tags(&r.props);
        self.push(&open) && self.text(&r.text) && self.push(&close)
    }
}

/// The list a paragraph is an item of: its tag and CSS `list-style-type`.
fn list_tag(p: &Paragraph) -> Option<(&'static str, &'static str)> {
    match p.props.bullet.as_ref()? {
        Bullet::None => None,
        Bullet::Char { char } => Some((
            "ul",
            match char.as_str() {
                "o" | "◦" | "○" => "circle",
                "§" | "▪" | "■" | "▫" | "□" => "square",
                _ => "disc",
            },
        )),
        Bullet::Picture { .. } => Some(("ul", "disc")),
        Bullet::AutoNum { scheme, .. } => Some(("ol", {
            let s = scheme.to_ascii_lowercase();
            if s.starts_with("alphalc") {
                "lower-alpha"
            } else if s.starts_with("alphauc") {
                "upper-alpha"
            } else if s.starts_with("romanlc") {
                "lower-roman"
            } else if s.starts_with("romanuc") {
                "upper-roman"
            } else {
                "decimal"
            }
        })),
    }
}

fn align_css(a: Align) -> Option<&'static str> {
    Some(match a {
        Align::Left => return None,
        Align::Center => "center",
        Align::Right => "right",
        Align::Justify | Align::JustLow | Align::Distributed | Align::ThaiDistributed => "justify",
    })
}

/// The tags around a run: a link, a span with the font, size, colour and highlight, and the
/// elements for bold, italic, underline, strike and super-/subscript, which every editor reads.
fn run_tags(p: &RunProps) -> (String, String) {
    let mut open = String::new();
    let mut close = Vec::new();
    if let Some(Hyperlink { action: Action::Url { url }, .. }) = &p.link
        && safe_url(url)
    {
        open.push_str(&format!("<a href=\"{}\">", esc_attr(url)));
        close.push("</a>");
    }
    let mut css = String::from("white-space:pre-wrap;");
    if let Some(f) = p.font.as_deref().filter(|f| !f.is_empty() && !f.starts_with('+')) {
        css.push_str(&format!("font-family:'{}';", f.replace(['\'', '"', ';', '<', '>'], "")));
    }
    if let Some(sz) = p.size.filter(|s| s.is_finite() && *s > 0.0) {
        css.push_str(&format!("font-size:{}pt;", trim_num(sz)));
    }
    if let Some(Fill::Solid { color }) = &p.fill
        && let Some(hex) = rgb_hex(color)
    {
        css.push_str(&format!("color:{hex};"));
    }
    if let Some(hex) = p.highlight.as_ref().and_then(rgb_hex) {
        css.push_str(&format!("background-color:{hex};"));
    }
    open.push_str(&format!("<span style=\"{css}\">"));
    close.push("</span>");
    let mut tag = |on: bool, o: &str, c: &'static str| {
        if on {
            open.push_str(o);
            close.push(c);
        }
    };
    tag(p.bold == Some(true), "<b>", "</b>");
    tag(p.italic == Some(true), "<i>", "</i>");
    tag(p.underline.as_deref().is_some_and(|u| !u.eq_ignore_ascii_case("none")), "<u>", "</u>");
    tag(matches!(p.strike, Some(Strike::Single | Strike::Double)), "<s>", "</s>");
    tag(p.baseline.is_some_and(|b| b > 0.0), "<sup>", "</sup>");
    tag(p.baseline.is_some_and(|b| b < 0.0), "<sub>", "</sub>");
    close.reverse();
    (open, close.concat())
}

fn trim_num(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `#rrggbb` for a colour already resolved to RGB.
fn rgb_hex(c: &ColorRef) -> Option<String> {
    match &c.base {
        ColorBase::Rgb { rgb } => Some(format!("#{:02x}{:02x}{:02x}", rgb.r, rgb.g, rgb.b)),
        _ => None,
    }
}

/// Link targets written into copied HTML: web, mail and phone addresses only.
fn safe_url(url: &str) -> bool {
    let l = url.trim_start().to_ascii_lowercase();
    ["http://", "https://", "mailto:", "tel:", "ftp://"].iter().any(|p| l.starts_with(p))
}

/// Text escaped for HTML.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{b}' => out.push_str("<br>"),
            c => out.push(c),
        }
    }
    out
}

fn esc_attr(s: &str) -> String {
    esc(s).replace('"', "&quot;")
}

/// A picture as PNG bytes: PNG as it is, anything the decoder reads (JPEG, GIF, BMP, TIFF, WebP)
/// re-encoded; `None` past the size limits or when it can't be read.
pub fn picture_png(data: &[u8]) -> Option<Vec<u8>> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(data.to_vec());
    }
    let img = image::load_from_memory(data).ok()?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || w > MAX_PNG_SIDE || h > MAX_PNG_SIDE || u64::from(w) * u64::from(h) > MAX_PNG_PIXELS {
        return None;
    }
    let mut out = Vec::new();
    img.to_rgba8().write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

/// An `<img>` for a picture at `w` × `h` points.
pub fn img_html(png: &[u8], w: f64, h: f64, alt: &str) -> String {
    let px = |v: f64| (v * 96.0 / 72.0).round().clamp(1.0, 100_000.0) as u32;
    format!("<img src=\"data:image/png;base64,{}\" width=\"{}\" height=\"{}\" alt=\"{}\">", base64_encode(png), px(w), px(h), esc_attr(alt))
}

// ---------------------------------------------------------------------------------------------
// The DeckCraft payload inside the HTML
// ---------------------------------------------------------------------------------------------

/// What a DeckCraft copy carries for another DeckCraft window: the session's clipboard.
#[derive(Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Wire {
    mark: String,
    shapes: Vec<Shape>,
    placeholders: Vec<Shape>,
    slides: Vec<Slide>,
    media: Vec<WireMedia>,
    text: Option<TextBody>,
    plain: String,
    theme: Option<WireTheme>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct WireMedia {
    item: MediaItem,
    /// The bytes, base64 (`MediaItem` keeps them out of its JSON).
    data: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireTheme {
    colors: deckcraft_color::ColorScheme,
    color_map: Vec<(String, String)>,
    fonts: deckcraft_model::theme::FontScheme,
}

/// The clipboard packed for [`CLIP_ATTR`], or `None` when it is too big to carry.
pub fn pack(clip: &crate::Clipboard) -> Option<String> {
    let wire = Wire {
        mark: clip.mark.clone(),
        shapes: clip.shapes.clone(),
        placeholders: clip.placeholders.clone(),
        slides: clip.slides.clone(),
        media: clip.media.iter().map(|m| WireMedia { item: m.clone(), data: base64_encode(&m.data) }).collect(),
        text: clip.text.clone(),
        plain: clip.plain.clone(),
        theme: clip.source_theme.as_ref().map(|t| WireTheme { colors: t.colors.clone(), color_map: t.color_map.clone(), fonts: t.fonts.clone() }),
    };
    let json = serde_json::to_vec(&wire).ok()?;
    let packed = miniz_oxide::deflate::compress_to_vec(&json, 6);
    let b64 = base64_encode(&packed);
    (b64.len() <= MAX_PAYLOAD).then(|| format!("{WIRE_PREFIX}{b64}"))
}

/// The DeckCraft copy carried in `html`, if any (another window's or this one's).
pub fn unpack(html: &str) -> Option<crate::Clipboard> {
    let at = html.find(CLIP_ATTR)?;
    let rest = html[at + CLIP_ATTR.len()..].trim_start().strip_prefix('=')?.trim_start();
    let quote = rest.chars().next().filter(|q| *q == '"' || *q == '\'')?;
    let rest = &rest[1..];
    let value = &rest[..rest.find(quote)?];
    let b64: String = value.trim().strip_prefix(WIRE_PREFIX)?.chars().filter(|c| !c.is_whitespace()).collect();
    let packed = base64_decode(&b64)?;
    let json = miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, MAX_UNPACKED).ok()?;
    let wire: Wire = serde_json::from_slice(&json).ok()?;
    let mut media = Vec::with_capacity(wire.media.len());
    for m in wire.media {
        let mut item = m.item;
        item.data = Arc::new(base64_decode(&m.data)?);
        media.push(item);
    }
    Some(crate::Clipboard {
        shapes: wire.shapes,
        placeholders: wire.placeholders,
        slides: wire.slides,
        media,
        text: wire.text,
        plain: wire.plain,
        source_theme: wire.theme.map(|t| crate::SourceTheme { colors: t.colors, color_map: t.color_map, fonts: t.fonts }),
        pastes: 0,
        mark: wire.mark,
    })
}

/// The whole copied HTML: `inner` (what other programs read) inside the element carrying the
/// DeckCraft payload, when there is one.
pub fn wrap(inner: &str, payload: Option<&str>) -> String {
    match payload {
        Some(p) => format!("<meta charset=\"utf-8\"><div {CLIP_ATTR}=\"{p}\">{inner}</div>"),
        None => format!("<meta charset=\"utf-8\">{inner}"),
    }
}

// ---------------------------------------------------------------------------------------------
// Paste: other programs' HTML
// ---------------------------------------------------------------------------------------------

/// A picture found in pasted HTML.
#[derive(Clone, Debug)]
pub struct PastedPicture {
    pub data: Arc<Vec<u8>>,
    /// Display size in points (0: the picture's own).
    pub w: f64,
    pub h: f64,
}

/// What pasted HTML holds, in DeckCraft's terms.
#[derive(Clone, Debug, Default)]
pub struct Imported {
    /// Its text with the formatting, when it has text (tables as tab-separated rows).
    pub body: Option<TextBody>,
    /// Its tables, each as rows of cell bodies.
    pub tables: Vec<Vec<Vec<TextBody>>>,
    /// Its pictures, in order.
    pub pictures: Vec<PastedPicture>,
    /// Pictures it names that could not be read (a web address, a file of another program).
    pub unread_pictures: usize,
    /// It has text outside its tables.
    pub loose: bool,
}

impl Imported {
    pub fn is_empty(&self) -> bool {
        self.body.is_none() && self.pictures.is_empty()
    }
}

/// Read pasted HTML. `files` are the paste's picture files: a picture the HTML names by a file or
/// relative address (Word and PowerPoint on Windows write `file:///…/clip_image001.png`) takes
/// the next of them, in order.
pub fn import_html(html: &str, files: &[Vec<u8>]) -> Option<Imported> {
    if html.len() > MAX_HTML {
        return None;
    }
    let next = std::cell::Cell::new(0usize);
    let unread = std::cell::Cell::new(0usize);
    let loader = |src: &str| -> Option<Arc<Vec<u8>>> {
        let l = src.trim().to_ascii_lowercase();
        let remote = l.starts_with("http:") || l.starts_with("https:") || l.starts_with("//") || l.starts_with("blob:") || l.starts_with("cid:");
        if !remote && let Some(f) = files.get(next.get()) {
            next.set(next.get() + 1);
            return Some(Arc::new(f.clone()));
        }
        unread.set(unread.get() + 1);
        None
    };
    let flow = craft_html::doc::parse_with(html, &loader);
    let mut out = Imported { unread_pictures: unread.get(), ..Default::default() };
    let mut paragraphs = Vec::new();
    let mut runs = 0usize;
    for block in &flow.blocks {
        match block {
            FBlock::Para(p) => {
                if let Some(para) = para_of(p, &mut out.pictures, &mut runs) {
                    out.loose |= para.runs.iter().any(|r| !r.text.trim().is_empty());
                    paragraphs.push(para);
                }
            }
            FBlock::Table(t) => {
                let mut rows = Vec::new();
                for row in &t.rows {
                    let mut cells = Vec::new();
                    let mut line = Paragraph::default();
                    for (ci, cell) in row.iter().enumerate() {
                        let mut body = Vec::new();
                        for b in &cell.blocks {
                            if let FBlock::Para(p) = b
                                && let Some(para) = para_of(p, &mut out.pictures, &mut runs)
                            {
                                body.push(para);
                            }
                        }
                        if ci > 0 {
                            line.runs.push(Run::new("\t"));
                        }
                        for (k, para) in body.iter().enumerate() {
                            if k > 0 {
                                line.runs.push(Run { text: String::new(), props: RunProps::default(), kind: RunKind::Break });
                            }
                            line.runs.extend(para.runs.iter().cloned());
                        }
                        if body.is_empty() {
                            body.push(Paragraph::default());
                        }
                        cells.push(TextBody { paragraphs: body, ..Default::default() });
                    }
                    paragraphs.push(line);
                    rows.push(cells);
                }
                out.tables.push(rows);
            }
        }
        if paragraphs.len() >= MAX_PARAS || runs >= MAX_RUNS {
            break;
        }
    }
    out.pictures.truncate(MAX_PICTURES);
    while paragraphs.last().is_some_and(|p: &Paragraph| p.runs.iter().all(|r| r.text.trim().is_empty())) {
        paragraphs.pop();
    }
    while paragraphs.first().is_some_and(|p: &Paragraph| p.runs.is_empty()) {
        paragraphs.remove(0);
    }
    if paragraphs.iter().any(|p| p.runs.iter().any(|r| !r.text.trim().is_empty() || matches!(r.kind, RunKind::Break))) {
        for p in &mut paragraphs {
            p.normalize();
        }
        out.body = Some(TextBody { paragraphs, ..Default::default() });
    }
    Some(out)
}

/// `html`'s text and formatting as a text body, or `None` when it has no text.
pub fn html_to_body(html: &str) -> Option<TextBody> {
    import_html(html, &[])?.body
}

/// A flow paragraph as a DeckCraft paragraph (its pictures go to `pictures`); `None` for a rule.
fn para_of(p: &Para, pictures: &mut Vec<PastedPicture>, runs: &mut usize) -> Option<Paragraph> {
    if matches!(p.kind, Kind::Rule) {
        return None;
    }
    let mut para = Paragraph::default();
    if let Some(l) = p.list {
        para.level = l.level.min(8);
        para.props.bullet = Some(if l.ordered {
            use craft_wordmodel::section::NumFormat;
            let scheme = match l.label.map(|lb| lb.format) {
                Some(NumFormat::LowerLetter) => "alphaLcPeriod",
                Some(NumFormat::UpperLetter) => "alphaUcPeriod",
                Some(NumFormat::LowerRoman) => "romanLcPeriod",
                Some(NumFormat::UpperRoman) => "romanUcPeriod",
                _ => "arabicPeriod",
            };
            Bullet::AutoNum { scheme: scheme.into(), start_at: l.start.max(1) }
        } else {
            Bullet::Char { char: "•".into() }
        });
    }
    para.props.align = p.align.map(|a| match a {
        craft_wordmodel::Align::Left => Align::Left,
        craft_wordmodel::Align::Center => Align::Center,
        craft_wordmodel::Align::Right => Align::Right,
        craft_wordmodel::Align::Justify => Align::Justify,
        craft_wordmodel::Align::Distribute => Align::Distributed,
    });
    let heading = match p.kind {
        Kind::Title => Some(28.0),
        Kind::Heading(1) => Some(24.0),
        Kind::Heading(2) => Some(18.0),
        Kind::Heading(_) => Some(14.0),
        _ => None,
    };
    let code = matches!(p.kind, Kind::Code);
    for inline in &p.inlines {
        if *runs >= MAX_RUNS {
            break;
        }
        match inline {
            Inline::Text(t, f) => {
                let mut props = run_props(f);
                if let Some(size) = heading {
                    props.bold.get_or_insert(true);
                    props.size.get_or_insert(size);
                }
                if code {
                    props.font.get_or_insert_with(|| "Courier New".into());
                }
                for (k, piece) in t.split(['\n', '\u{b}']).enumerate() {
                    if k > 0 {
                        para.runs.push(Run { text: String::new(), props: props.clone(), kind: RunKind::Break });
                    }
                    let piece = piece.replace('\u{a0}', " ");
                    if !piece.is_empty() {
                        para.runs.push(Run::with(piece, props.clone()));
                        *runs += 1;
                    }
                }
            }
            Inline::Image(img) => {
                if pictures.len() < MAX_PICTURES {
                    pictures.push(PastedPicture { data: img.data.clone(), w: f64::from(img.w), h: f64::from(img.h) });
                }
            }
            Inline::Equation { linear, .. } => para.runs.push(Run::new(linear)),
            Inline::Ruby { base, fmt, .. } => para.runs.push(Run::with(base.clone(), run_props(fmt))),
            Inline::Field { result, fmt, .. } => para.runs.push(Run::with(result.clone(), run_props(fmt))),
            Inline::Control { text, fmt, .. } => para.runs.push(Run::with(text.clone(), run_props(fmt))),
            _ => {}
        }
    }
    Some(para)
}

/// A flow run's formatting as DeckCraft run properties. What the source leaves unsaid stays unset,
/// so it takes the look of the place it lands in.
fn run_props(f: &Fmt) -> RunProps {
    let mut p = RunProps::default();
    if f.bold {
        p.bold = Some(true);
    }
    if f.italic {
        p.italic = Some(true);
    }
    if f.underline {
        p.underline = Some("sng".into());
    }
    if f.strike {
        p.strike = Some(Strike::Single);
    }
    if f.sup {
        p.baseline = Some(0.3);
    } else if f.sub {
        p.baseline = Some(-0.25);
    }
    if let Some(s) = f.size.filter(|s| s.is_finite() && *s >= 1.0) {
        p.size = Some(f64::from(s.min(4000.0)));
    }
    if let Some(font) = f.font.as_deref() {
        let face = font.split(',').next().unwrap_or("").trim().trim_matches(['\'', '"']).trim();
        if !face.is_empty() && !matches!(face.to_ascii_lowercase().as_str(), "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy" | "inherit")
        {
            p.font = Some(face.chars().take(64).collect());
        }
    }
    // A fixed-width face (the importer marks it as code, keeping the paragraph's own face in
    // `font`): Courier New, unless the face named is fixed-width itself.
    let fixed = |n: &str| ["mono", "courier", "consolas", "menlo", "code"].iter().any(|k| n.to_ascii_lowercase().contains(k));
    if f.code && !p.font.as_deref().is_some_and(fixed) {
        p.font = Some("Courier New".into());
    }
    if let Some(c) = &f.color {
        p.fill = Some(Fill::Solid { color: ColorRef::rgb(deckcraft_color::Rgba::rgb(c.0, c.1, c.2)) });
    }
    if let Some(c) = &f.background {
        p.highlight = Some(ColorRef::rgb(deckcraft_color::Rgba::rgb(c.0, c.1, c.2)));
    }
    if let Some(url) = f.link.as_deref().filter(|u| !u.trim().is_empty() && !u.starts_with('#')) {
        p.link = Some(Hyperlink {
            action: Action::Url { url: url.chars().take(2048).collect() },
            tooltip: String::new(),
            highlight_click: false,
            sound: None,
            stop_sound: false,
            zoom_return: None,
        });
    }
    p
}

/// Whether the HTML's words and the paste's plain text say the same thing. List labels, bullets,
/// spacing and punctuation are left out of the comparison: programs write them differently in the
/// plain text (ONLYOFFICE's U+F0B7 and a tab, Word's `1.`).
pub fn same_words(html_plain: &str, pasted: &str) -> bool {
    let fold = |s: &str| -> String {
        let mut out = String::new();
        for line in s.lines() {
            out.extend(strip_label(line).chars().filter(|c| c.is_alphanumeric()));
        }
        out
    };
    fold(html_plain) == fold(pasted)
}

/// A line without a leading list label (`•`, `-`, `1.`, `a)`, `iv.`).
fn strip_label(line: &str) -> &str {
    let t = line.trim_start();
    let mut chars = t.char_indices();
    match chars.next() {
        Some((_, c)) if "•·▪◦o\u{f0b7}\u{f0a7}\u{f076}§-*–—".contains(c) => {
            let rest = &t[c.len_utf8()..];
            if rest.starts_with([' ', '\t']) {
                return rest;
            }
            t
        }
        Some(_) => {
            let end = t.find(['.', ')']).filter(|&e| e > 0 && e <= 4);
            match end {
                Some(e) if t[..e].chars().all(|c| c.is_ascii_alphanumeric()) && t[e + 1..].starts_with([' ', '\t']) => &t[e + 1..],
                _ => t,
            }
        }
        None => t,
    }
}

/// Whether `kind` can be shared while editing live (see deckcraft-live's net): plain shapes,
/// groups and connectors.
pub fn shareable_kind(kind: &ShapeKind) -> bool {
    matches!(kind, ShapeKind::Shape | ShapeKind::Group { .. } | ShapeKind::Connector { .. })
}

#[cfg(test)]
#[path = "richclip_tests.rs"]
mod tests;
