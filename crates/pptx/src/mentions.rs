//! Comment ids and @mentions in the modern comment parts.
//!
//! # Format
//!
//! The text of a comment keeps the mention as plain `@<label>` text, so every reader (PowerPoint,
//! LibreOffice, the legacy `comment*.xml` part) shows it. The structured mention travels in the
//! modern comment part (`ppt/comments/modernComment*.xml`): each `p188:cm` or `p188:reply` that
//! mentions someone ends with an extension list that readers which do not know it skip:
//!
//! ```xml
//! <p188:extLst>
//!   <p:ext xmlns:p="…/presentationml/2006/main" uri="{6B0C2A5E-3D9F-4E2B-8A71-2F4C9D1E7B30}">
//!     <cmn:mentionLst xmlns:cmn="urn:craft:comment-mentions:1">
//!       <cmn:mention id="nc:ada" label="Ada Lovelace"/>
//!       <cmn:mention id="mailto:bob@example.org" label="bob@example.org"/>
//!     </cmn:mentionLst>
//!   </p:ext>
//! </p188:extLst>
//! ```
//!
//! `id` is `nc:<Nextcloud user id>` or `mailto:<address>`. The comment's own stable id is the
//! `id` GUID of its `p188:cm` / `p188:reply`: a comment DeckCraft added writes its id there (each
//! id once in the package), and a comment read from a file takes the id the file gave it.
//!
//! The parts come from `craft-pptx`; this module patches them after export and reads them after
//! import, matching the comments by their order in the part.

use std::collections::HashSet;

use deckcraft_model::{Comment, Mention, Presentation};

/// The modern comments relationship (PowerPoint 2021+), as `craft-pptx` writes it.
const RT_COMMENTS_MODERN: &str = "http://schemas.microsoft.com/office/2018/10/relationships/comments";
/// The extension's `uri`: ours, so other readers skip it.
pub const EXT_URI: &str = "{6B0C2A5E-3D9F-4E2B-8A71-2F4C9D1E7B30}";
/// The namespace of the mention list.
pub const NS_MENTIONS: &str = "urn:craft:comment-mentions:1";
const NS_P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
/// The longest comment id taken from a file.
const MAX_ID: usize = 128;
/// The writer's caps (`craft-pptx`): threads per part, replies per thread.
const MAX_THREADS: usize = 10_000;
const MAX_REPLIES: usize = 1000;

fn has_any(p: &Presentation) -> bool {
    p.slides.iter().any(|s| {
        s.comments.iter().any(|c| !c.id.is_empty() || !c.mentions.is_empty() || c.replies.iter().any(|r| !r.id.is_empty() || !r.mentions.is_empty()))
    })
}

/// The modern comment part of each slide, in slide order (`None` for a slide without one).
fn modern_parts(rels_of: &mut dyn FnMut(&str) -> craft_opc::Rels, slide_targets: &[Option<String>]) -> Vec<Option<String>> {
    let mut seen = HashSet::new();
    slide_targets
        .iter()
        .map(|t| {
            let t = t.as_ref()?;
            let rels = rels_of(t);
            let part = rels.list.iter().find(|r| r.ty == RT_COMMENTS_MODERN && !r.external)?.target.clone();
            // A part two slides name belongs to the first (as the reader reads it).
            seen.insert(craft_opc::normalize(&part)).then_some(part)
        })
        .collect()
}

/// The slide parts in presentation order.
fn slide_targets(pres_bytes: &[u8], pres_rels: &craft_opc::Rels) -> Vec<Option<String>> {
    let Ok(pres_el) = craft_drawingml::xmlx::parse(pres_bytes) else { return vec![] };
    let Some(list) = pres_el.child(craft_xml::Local("sldIdLst")) else { return vec![] };
    list.children(craft_xml::Local("sldId"))
        .take(crate::MAX_SLIDE_ENTRIES)
        .map(|s| s.attr_local("r:id").and_then(|rid| pres_rels.target(rid)).map(str::to_owned))
        .collect()
}

// ---- export ----

/// Write the comments' ids and mentions into the modern parts of an exported package.
pub(crate) fn patch_export(p: &Presentation, bytes: Vec<u8>) -> Result<Vec<u8>, crate::PptxError> {
    if !has_any(p) {
        return Ok(bytes);
    }
    let write_err = |e: craft_opc::Error| crate::PptxError::Write(e.to_string());
    let pkg = craft_opc::Package::open(&bytes, &craft_pptx::LIMITS).map_err(write_err)?;
    let root_rels = pkg.rels("");
    let pres_path = root_rels.first("officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "ppt/presentation.xml".into());
    let pres_rels = pkg.rels(&pres_path);
    let Some(pres_bytes) = pkg.get(&pres_path) else { return Ok(bytes) };
    let targets = slide_targets(pres_bytes, &pres_rels);
    let parts = modern_parts(&mut |t| pkg.rels(t), &targets);
    let mut used: HashSet<String> = HashSet::new();
    let mut patches = std::collections::HashMap::new();
    for (slide, part) in p.slides.iter().zip(&parts) {
        let Some(part) = part else { continue };
        let Some(xml) = pkg.get(part).and_then(|b| std::str::from_utf8(b).ok()) else { continue };
        patches.insert(part.clone(), patch_part(xml, &slide.comments, &mut used).into_bytes());
    }
    if patches.is_empty() {
        return Ok(bytes);
    }
    let entries: Vec<(String, Vec<u8>)> = pkg
        .names()
        .filter_map(|name| {
            let data = patches.remove(name).or_else(|| pkg.get(name).map(<[u8]>::to_vec))?;
            Some((name.to_string(), data))
        })
        .collect();
    craft_opc::zip_entries(&entries).map_err(write_err)
}

/// The comments in the order the writer puts their elements: each thread, then its replies.
fn written_order(list: &[Comment]) -> Vec<&Comment> {
    let mut out = vec![];
    for c in list.iter().take(MAX_THREADS) {
        out.push(c);
        out.extend(c.replies.iter().take(MAX_REPLIES));
    }
    out
}

/// One modern part as `craft-pptx` wrote it, with the comments' own ids in the `id` attributes
/// (each id once in the package) and a mention list before each mentioning comment's end tag.
fn patch_part(xml: &str, comments: &[Comment], used: &mut HashSet<String>) -> String {
    let order = written_order(comments);
    let mut out = String::with_capacity(xml.len() + 256);
    let mut next = 0usize;
    // The open elements' comments (a thread, then a reply inside it).
    let mut open: Vec<Option<&Comment>> = vec![];
    let mut rest = xml;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with("<p188:cm ") || rest.starts_with("<p188:reply ") {
            let end = rest.find('>').map_or(rest.len(), |e| e + 1);
            let tag = &rest[..end];
            let c = order.get(next).copied();
            next += 1;
            out.push_str(&with_id(tag, c, used));
            if !tag.ends_with("/>") {
                open.push(c);
            }
            rest = &rest[end..];
            continue;
        }
        if rest.starts_with("</p188:cm>") || rest.starts_with("</p188:reply>") {
            if let Some(Some(c)) = open.pop() {
                out.push_str(&mention_ext(&c.mentions));
            }
            let end = rest.find('>').map_or(rest.len(), |e| e + 1);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        out.push('<');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

/// The start tag with the comment's id when it is a GUID not used yet in the package; else the
/// writer's own id (also kept as used).
fn with_id(tag: &str, c: Option<&Comment>, used: &mut HashSet<String>) -> String {
    let Some(start) = tag.find(" id=\"").map(|i| i + 5) else { return tag.to_owned() };
    let Some(len) = tag[start..].find('"') else { return tag.to_owned() };
    let written = &tag[start..start + len];
    let own = c.map(|c| c.id.to_ascii_uppercase()).filter(|id| deckcraft_model::is_comment_guid(id) && !used.contains(id));
    let id = own.unwrap_or_else(|| written.to_owned());
    used.insert(id.clone());
    format!("{}{}{}", &tag[..start], id, &tag[start + len..])
}

fn mention_ext(mentions: &[Mention]) -> String {
    if mentions.is_empty() {
        return String::new();
    }
    let mut s = format!(r#"<p188:extLst><p:ext xmlns:p="{NS_P}" uri="{EXT_URI}"><cmn:mentionLst xmlns:cmn="{NS_MENTIONS}">"#);
    for m in mentions.iter().take(Mention::MAX_PER_COMMENT) {
        s.push_str(&format!(r#"<cmn:mention id="{}" label="{}"/>"#, escape(&m.file_id()), escape(&m.label)));
    }
    s.push_str("</cmn:mentionLst></p:ext></p188:extLst>");
    s
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

// ---- import ----

/// What one comment element in a modern part says: its id and mentions, and its replies'.
struct Read {
    id: String,
    mentions: Vec<Mention>,
    replies: Vec<Read>,
}

/// Give the imported comments the ids and mentions their modern parts hold. A slide whose part
/// does not list the comments the reader took (a slide with several parts, a damaged one) is
/// left as it is.
pub(crate) fn apply_import(bytes: &[u8], pres: &mut Presentation) {
    if pres.slides.iter().all(|s| s.comments.is_empty()) {
        return;
    }
    let Ok(mut pkg) = craft_opc::LazyPackage::open(bytes, &craft_pptx::LIMITS) else { return };
    let root_rels = pkg.rels("").unwrap_or_default();
    let pres_path = root_rels.first("officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "ppt/presentation.xml".into());
    let Ok(Some(pres_bytes)) = pkg.read_limited(&pres_path, craft_pptx::MAX_XML_PART as u64) else { return };
    let pres_rels = pkg.rels(&pres_path).unwrap_or_default();
    let targets = slide_targets(&pres_bytes, &pres_rels);
    let parts = modern_parts(&mut |t| pkg.rels(t).unwrap_or_default(), &targets);
    for (slide, part) in pres.slides.iter_mut().zip(parts) {
        let Some(part) = part else { continue };
        if slide.comments.is_empty() {
            continue;
        }
        let Ok(Some(xml)) = pkg.read_limited(&part, craft_pptx::MAX_XML_PART as u64) else { continue };
        let Ok(root) = craft_drawingml::xmlx::parse(&xml) else { continue };
        let read: Vec<Read> = root.children(craft_xml::Local("cm")).take(MAX_THREADS).map(|e| read_one(e, 0)).collect();
        if read.len() != slide.comments.len() {
            continue;
        }
        let s = std::sync::Arc::make_mut(slide);
        for (c, r) in s.comments.iter_mut().zip(read) {
            apply(c, r);
        }
    }
}

fn apply(c: &mut Comment, r: Read) {
    c.id = r.id;
    c.mentions = r.mentions;
    if c.replies.len() == r.replies.len() {
        for (c, r) in c.replies.iter_mut().zip(r.replies) {
            apply(c, r);
        }
    }
}

fn read_one(e: &craft_xml::El, depth: usize) -> Read {
    let id = e.attr_local("id").map(str::trim).filter(|id| !id.is_empty() && id.len() <= MAX_ID && !id.chars().any(char::is_control));
    let replies = if depth < 4 {
        e.child(craft_xml::Local("replyLst"))
            .map(|l| l.children(craft_xml::Local("reply")).take(MAX_REPLIES).map(|r| read_one(r, depth + 1)).collect())
            .unwrap_or_default()
    } else {
        vec![]
    };
    Read { id: id.unwrap_or("").to_owned(), mentions: read_mentions(e), replies }
}

fn read_mentions(e: &craft_xml::El) -> Vec<Mention> {
    let mut out: Vec<Mention> = vec![];
    let Some(list) = e.child(craft_xml::Local("extLst")) else { return out };
    for ext in list.children(craft_xml::Local("ext")).filter(|x| x.attr_local("uri") == Some(EXT_URI)) {
        for m in ext.children(craft_xml::Local("mentionLst")).flat_map(|l| l.children(craft_xml::Local("mention"))) {
            if out.len() >= Mention::MAX_PER_COMMENT {
                return out;
            }
            let (Some(id), Some(label)) = (m.attr_local("id"), m.attr_local("label")) else { continue };
            if let Some(m) = Mention::from_file_id(id, label)
                && !out.iter().any(|o| o.kind == m.kind && o.id == m.id)
            {
                out.push(m);
            }
        }
    }
    out
}
