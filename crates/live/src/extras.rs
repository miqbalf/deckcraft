//! Everything of a [`Presentation`] outside slides' and shapes' shared keys, as `extras` values:
//! what an exclusive step shares besides the free writes.
//!
//! The room's document has a fourth root, `extras` ([`crate::schema::EXTRAS`]): a map from a key
//! to a JSON value (kept as JSON text), the last writer wins, written only under the room's step
//! lock. This module says which key holds which part of the deck ([`diff`]) and how a value goes
//! back into a deck ([`overlay`], [`apply_slide`]).
//!
//! # Keys
//!
//! | Deck part | Key | Value |
//! |---|---|---|
//! | `slide_size`, `notes_size` | `size` | `{"slide": Size, "notes": Size}` |
//! | `masters` | `master/<id>`, `master/_order` | a master with its theme and layouts; the masters' order |
//! | `notes_master`, `handout_master` | `notesMaster`, `handoutMaster` | the master, or `null` for none |
//! | `show`, `header_footer`, `props` | `show`, `headerFooter`, `props` | serde JSON |
//! | `default_text_style`, `first_slide_number` | `textStyle`, `firstNumber` | serde JSON |
//! | `embedded_fonts`, `table_styles`, `tags` | `fonts`, `tableStyles`, `tags` | serde JSON |
//! | `kept_parts`, `guides`, `raw_ext` | `kept`, `guides`, `rawExt` | serde JSON |
//! | `sections`, `custom_shows` | `sections`, `customShows` | serde JSON (which section a slide is in stays its `section` key) |
//! | `media` | `media/<id>`, `media/_order` | `{"item": MediaItem, "data": base64}`; the items' order |
//! | a slide's `animations` | `slide/<id>/timing` | serde JSON |
//! | a slide's `comments` | `slide/<id>/comments` | serde JSON |
//! | a slide's `tags`, `raw_ext`, `has_notes_slide` | `slide/<id>/keep` | `{"tags", "rawExt", "hasNotes"}` |
//!
//! Ids in keys are the schema's base 36 ([`crate::schema::id_key`]). A removed master or media
//! item is written as `null`, never left out: **the file is the truth for a key until the key
//! exists in `extras`; after that the value in `extras` wins.** A step that changes a shape's
//! table, chart or kept parts writes the shape's own `kind` or `keep` key, as a free write; a
//! step's `next_id` stays the file's (every id minted live comes from the peer's block).
//!
//! # Total
//!
//! [`diff`] checks its own result: it applies the values it found to a copy of `before` and
//! compares that with `after`, part by part. A change it cannot carry exactly is an error
//! ([`ExtrasError::NotTotal`]), never a value that would leave the other editors with another
//! deck. A new [`Presentation`] field fails to compile here until it is classed.
//!
//! # Bytes
//!
//! There is no live blob store in production (WordCraft runs without one too): a media item's
//! bytes travel inline as base64 inside the step's op, under the room's step size cap.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use deckcraft_model::{Master, MediaItem, Presentation, Size, Slide, SlideId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::schema::{id_key, parse_key};

/// The shape of the `extras` values (part of the schema revision, [`crate::schema::SCHEMA_REV`]).
/// Raise both when the JSON of any value changes shape.
pub const EXTRAS_FORMAT: u32 = 1;

pub const SIZE: &str = "size";
pub const MASTER: &str = "master/";
pub const MASTER_ORDER: &str = "master/_order";
pub const NOTES_MASTER: &str = "notesMaster";
pub const HANDOUT_MASTER: &str = "handoutMaster";
pub const SHOW: &str = "show";
pub const HEADER_FOOTER: &str = "headerFooter";
pub const PROPS: &str = "props";
pub const TEXT_STYLE: &str = "textStyle";
pub const FIRST_NUMBER: &str = "firstNumber";
pub const FONTS: &str = "fonts";
pub const TABLE_STYLES: &str = "tableStyles";
pub const TAGS: &str = "tags";
pub const KEPT: &str = "kept";
pub const GUIDES: &str = "guides";
pub const RAW_EXT: &str = "rawExt";
pub const SECTIONS: &str = "sections";
pub const CUSTOM_SHOWS: &str = "customShows";
pub const MEDIA: &str = "media/";
pub const MEDIA_ORDER: &str = "media/_order";
pub const SLIDE: &str = "slide/";
pub const TIMING: &str = "timing";
pub const COMMENTS: &str = "comments";
pub const SLIDE_KEEP: &str = "keep";

/// One `extras` write: a key and its new value (`null` for a removed master or media item).
pub type Write = (String, Value);

/// Why a change outside slides' shared keys could not be turned into `extras` values. Nothing was
/// written when it is returned.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ExtrasError {
    /// A part of the deck did not serialise.
    #[error("{0} did not serialise")]
    Write(String),
    /// The values found do not bring `before` to `after` for this part.
    #[error("the change to {0} cannot be shared as a step")]
    NotTotal(String),
}

/// `size`.
#[derive(Serialize, Deserialize)]
struct Sizes {
    slide: Size,
    notes: Size,
}

/// `media/<id>`.
#[derive(Serialize, Deserialize)]
struct MediaValue {
    item: MediaItem,
    /// The bytes, base64; absent for a linked item and for bytes in the blob store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data: Option<String>,
    /// The bytes in the room's blob store ([`crate::blob`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blob: Option<BlobName>,
}

/// Bytes in the room's blob store: their SHA-256 and length.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobName {
    pub sha256: String,
    pub len: u64,
}

/// `slide/<id>/keep`.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SlideKeep {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tags: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_ext: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    has_notes: bool,
}

impl SlideKeep {
    fn of(s: &Slide) -> SlideKeep {
        SlideKeep { tags: s.tags.clone(), raw_ext: s.raw_ext.clone(), has_notes: s.has_notes_slide }
    }
}

/// The key of slide `id`'s part `part` ([`TIMING`], [`COMMENTS`], [`SLIDE_KEEP`]).
#[must_use]
pub fn slide_key(id: SlideId, part: &str) -> String {
    format!("{SLIDE}{}/{part}", id_key(id.0))
}

/// The slide and part a slide key names.
fn slide_part(key: &str) -> Option<(SlideId, &str)> {
    let rest = key.strip_prefix(SLIDE)?;
    let (id, part) = rest.split_once('/')?;
    Some((SlideId(parse_key(id)?), part))
}

/// Whether `key` is a presentation-level key (not a slide's).
fn deck_level(key: &str) -> bool {
    !key.starts_with(SLIDE)
}

fn to_value<T: Serialize>(what: &str, v: &T) -> Result<Value, ExtrasError> {
    serde_json::to_value(v).map_err(|_| ExtrasError::Write(what.to_owned()))
}

fn read<T: DeserializeOwned>(key: &str, v: &Value) -> Option<T> {
    match T::deserialize(v) {
        Ok(x) => Some(x),
        Err(e) => {
            log::warn!("deckcraft-live: extras value {key} does not read ({e}); the file's is used");
            None
        }
    }
}

/// `m` as its value: the bytes inline, or (over [`crate::blob::INLINE_MAX`], when they are in the
/// room's store, `stored`) by name.
fn media_value(m: &MediaItem, stored: &dyn Fn(&str) -> bool) -> Result<Value, ExtrasError> {
    if m.link.is_none() && m.data.len() > crate::blob::INLINE_MAX {
        let sha256 = crate::blob::sha256_hex(&m.data);
        if stored(&sha256) {
            let blob = BlobName { sha256, len: m.data.len() as u64 };
            return to_value("media", &MediaValue { item: m.clone(), data: None, blob: Some(blob) });
        }
    }
    let data = m.link.is_none().then(|| STANDARD.encode(m.data.as_slice()));
    to_value("media", &MediaValue { item: m.clone(), data, blob: None })
}

/// The blob store names among `values` whose bytes this process does not have yet: a window
/// fetches them, and the worker saves no file while any is missing.
#[must_use]
pub fn unresolved(values: &BTreeMap<String, Value>) -> Vec<String> {
    values
        .iter()
        .filter(|(k, _)| k.starts_with(MEDIA) && k.as_str() != MEDIA_ORDER)
        .filter_map(|(_, v)| v.get("blob").and_then(|b| b.get("sha256")).and_then(Value::as_str))
        .filter(|sha| crate::blob::is_sha256(sha) && crate::blob::known(sha).is_none())
        .map(str::to_owned)
        .collect()
}

/// Every blob store name among `values`.
#[must_use]
pub fn stored_names(values: &BTreeMap<String, Value>) -> Vec<String> {
    values
        .iter()
        .filter(|(k, _)| k.starts_with(MEDIA) && k.as_str() != MEDIA_ORDER)
        .filter_map(|(_, v)| v.get("blob").and_then(|b| b.get("sha256")).and_then(Value::as_str))
        .filter(|sha| crate::blob::is_sha256(sha))
        .map(str::to_owned)
        .collect()
}

fn media_of(key: &str, v: &Value) -> Option<MediaItem> {
    let mv: MediaValue = read(key, v)?;
    let mut item = mv.item;
    if let Some(b) = mv.blob {
        // Bytes not fetched yet read as empty, and come in with the next rebuild once they are.
        item.data = crate::blob::known(&b.sha256).filter(|d| d.len() as u64 == b.len).unwrap_or_default();
        return Some(item);
    }
    if let Some(d) = mv.data {
        match STANDARD.decode(d.as_bytes()) {
            Ok(bytes) => item.data = Arc::new(bytes),
            Err(_) => {
                log::warn!("deckcraft-live: extras value {key} has bytes that do not decode; the file's is used");
                return None;
            }
        }
    }
    Some(item)
}

fn same_master(a: &Arc<Master>, b: &Arc<Master>) -> bool {
    Arc::ptr_eq(a, b) || a == b
}

fn same_media(a: &MediaItem, b: &MediaItem) -> bool {
    a.id == b.id && a.name == b.name && a.content_type == b.content_type && a.link == b.link && (Arc::ptr_eq(&a.data, &b.data) || a.data == b.data)
}

/// The `extras` writes that bring `before` to `after` outside slides' and shapes' shared keys, in
/// canonical order (by key, the order keys last). Checked: applied to `before`, they give
/// `after`'s every part outside the slides' free keys.
///
/// # Errors
/// [`ExtrasError`]: a part that does not serialise, or a change the values do not carry.
pub fn diff(before: &Presentation, after: &Presentation) -> Result<Vec<Write>, ExtrasError> {
    diff_with(before, after, &|_| false)
}

/// [`diff`], naming bytes over [`crate::blob::INLINE_MAX`] that are in the room's blob store
/// (`stored`) instead of writing them inline.
///
/// # Errors
/// [`ExtrasError`].
pub fn diff_with(before: &Presentation, after: &Presentation, stored: &dyn Fn(&str) -> bool) -> Result<Vec<Write>, ExtrasError> {
    let mut out: BTreeMap<String, Value> = BTreeMap::new();
    let mut whole = |key: &str, changed: bool, v: Result<Value, ExtrasError>| -> Result<(), ExtrasError> {
        if changed {
            out.insert(key.to_owned(), v?);
        }
        Ok(())
    };
    whole(
        SIZE,
        before.slide_size != after.slide_size || before.notes_size != after.notes_size,
        to_value(SIZE, &Sizes { slide: after.slide_size, notes: after.notes_size }),
    )?;
    let same_opt = |a: &Option<Arc<Master>>, b: &Option<Arc<Master>>| match (a, b) {
        (Some(x), Some(y)) => same_master(x, y),
        (None, None) => true,
        _ => false,
    };
    whole(NOTES_MASTER, !same_opt(&before.notes_master, &after.notes_master), to_value(NOTES_MASTER, &after.notes_master))?;
    whole(HANDOUT_MASTER, !same_opt(&before.handout_master, &after.handout_master), to_value(HANDOUT_MASTER, &after.handout_master))?;
    whole(SHOW, before.show != after.show, to_value(SHOW, &after.show))?;
    whole(HEADER_FOOTER, before.header_footer != after.header_footer, to_value(HEADER_FOOTER, &after.header_footer))?;
    whole(PROPS, before.props != after.props, to_value(PROPS, &after.props))?;
    whole(TEXT_STYLE, before.default_text_style != after.default_text_style, to_value(TEXT_STYLE, &after.default_text_style))?;
    whole(FIRST_NUMBER, before.first_slide_number != after.first_slide_number, to_value(FIRST_NUMBER, &after.first_slide_number))?;
    whole(FONTS, before.embedded_fonts != after.embedded_fonts, to_value(FONTS, &after.embedded_fonts))?;
    whole(TABLE_STYLES, before.table_styles != after.table_styles, to_value(TABLE_STYLES, &after.table_styles))?;
    whole(TAGS, before.tags != after.tags, to_value(TAGS, &after.tags))?;
    whole(KEPT, before.kept_parts != after.kept_parts, to_value(KEPT, &after.kept_parts))?;
    whole(GUIDES, before.guides != after.guides, to_value(GUIDES, &after.guides))?;
    whole(RAW_EXT, before.raw_ext != after.raw_ext, to_value(RAW_EXT, &after.raw_ext))?;
    // Which section a slide is in travels as the slide's `section` key; the sections themselves
    // (names, count) and the custom shows only when a step changed more than the free writes do.
    let names = |p: &Presentation| p.sections.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    whole(
        SECTIONS,
        names(before) != names(after) || (before.sections != after.sections && !crate::sections::consistent(after)),
        to_value(SECTIONS, &after.sections),
    )?;
    whole(CUSTOM_SHOWS, after.custom_shows != crate::sections::shows_less_gone(before, after), to_value(CUSTOM_SHOWS, &after.custom_shows))?;
    // Masters, by id.
    let was: HashMap<_, _> = before.masters.iter().map(|m| (m.id, m)).collect();
    let now: BTreeSet<_> = after.masters.iter().map(|m| m.id).collect();
    for m in &after.masters {
        if !was.get(&m.id).is_some_and(|b| same_master(b, m)) {
            out.insert(format!("{MASTER}{}", id_key(m.id.0)), to_value("master", &**m)?);
        }
    }
    for m in &before.masters {
        if !now.contains(&m.id) {
            out.insert(format!("{MASTER}{}", id_key(m.id.0)), Value::Null);
        }
    }
    let ids = |p: &Presentation| p.masters.iter().map(|m| m.id.0).collect::<Vec<_>>();
    if ids(before) != ids(after) {
        out.insert(MASTER_ORDER.to_owned(), to_value(MASTER_ORDER, &ids(after))?);
    }
    // Media items, by id.
    let was: HashMap<_, _> = before.media.iter().map(|m| (m.id, m)).collect();
    let now: BTreeSet<_> = after.media.iter().map(|m| m.id).collect();
    for m in &after.media {
        if !was.get(&m.id).is_some_and(|b| same_media(b, m)) {
            out.insert(format!("{MEDIA}{}", id_key(m.id.0)), media_value(m, stored)?);
        }
    }
    // A media item is never removed in a live room (review C1): another editor's shape may use it
    // by now (a slide duplicated during the step). One nothing uses costs only file size; the
    // room keeps it, and the holder takes the room's deck after its step.
    let _ = &now;
    let ids = |p: &Presentation| p.media.iter().map(|m| m.id.0).collect::<Vec<_>>();
    if ids(before) != ids(after) {
        out.insert(MEDIA_ORDER.to_owned(), to_value(MEDIA_ORDER, &ids(after))?);
    }
    // Each slide's parts the free writes do not carry.
    let earlier: HashMap<SlideId, &Arc<Slide>> = before.slides.iter().map(|s| (s.id, s)).collect();
    for s in &after.slides {
        let b = earlier.get(&s.id);
        if b.is_some_and(|b| Arc::ptr_eq(b, s)) {
            continue;
        }
        let blank = Slide::default();
        let b: &Slide = b.map_or(&blank, |b| b.as_ref());
        if b.animations != s.animations {
            out.insert(slide_key(s.id, TIMING), to_value(TIMING, &s.animations)?);
        }
        if b.comments != s.comments {
            out.insert(slide_key(s.id, COMMENTS), to_value(COMMENTS, &s.comments)?);
        }
        if SlideKeep::of(b) != SlideKeep::of(s) {
            out.insert(slide_key(s.id, SLIDE_KEEP), to_value(SLIDE_KEEP, &SlideKeep::of(s))?);
        }
    }
    let writes = canonical(out);
    check(before, after, &writes)?;
    Ok(writes)
}

/// `values` in the order every replica applies them: by key, then the order keys.
fn canonical(values: BTreeMap<String, Value>) -> Vec<Write> {
    let (orders, rest): (Vec<Write>, Vec<Write>) = values.into_iter().partition(|(k, _)| k == MASTER_ORDER || k == MEDIA_ORDER);
    rest.into_iter().chain(orders).collect()
}

/// The parts of `a` and `b` outside the slides that differ, named by their keys. Every field is
/// listed, so a new one does not compile until it is classed. `next_id` and the id block are
/// allocation state.
fn outside_differs(a: &Presentation, b: &Presentation) -> Vec<&'static str> {
    // `a` may keep media items `b` dropped (a live room never removes one, review C1).
    let kept: Vec<&MediaItem> = a.media.iter().filter(|m| b.media.iter().any(|x| x.id == m.id)).collect();
    let media_same = kept.len() == b.media.len() && kept.iter().zip(&b.media).all(|(x, y)| same_media(x, y));
    let Presentation {
        slide_size,
        notes_size,
        slides: _,
        masters,
        notes_master,
        handout_master,
        sections,
        custom_shows,
        show,
        header_footer,
        props,
        default_text_style,
        media,
        first_slide_number,
        next_id: _,
        embedded_fonts,
        table_styles,
        tags,
        kept_parts,
        guides,
        raw_ext,
        id_block: _,
    } = a;
    let mut out = Vec::new();
    let mut part = |k: &'static str, same: bool| {
        if !same {
            out.push(k);
        }
    };
    part(SIZE, *slide_size == b.slide_size && *notes_size == b.notes_size);
    part(MASTER, masters.len() == b.masters.len() && masters.iter().zip(&b.masters).all(|(x, y)| same_master(x, y)));
    part(NOTES_MASTER, *notes_master == b.notes_master);
    part(HANDOUT_MASTER, *handout_master == b.handout_master);
    part(SECTIONS, *sections == b.sections);
    part(CUSTOM_SHOWS, *custom_shows == b.custom_shows);
    part(SHOW, *show == b.show);
    part(HEADER_FOOTER, *header_footer == b.header_footer);
    part(PROPS, *props == b.props);
    part(TEXT_STYLE, *default_text_style == b.default_text_style);
    let _ = media;
    part(MEDIA, media_same);
    part(FIRST_NUMBER, *first_slide_number == b.first_slide_number);
    part(FONTS, *embedded_fonts == b.embedded_fonts);
    part(TABLE_STYLES, *table_styles == b.table_styles);
    part(TAGS, *tags == b.tags);
    part(KEPT, *kept_parts == b.kept_parts);
    part(GUIDES, *guides == b.guides);
    part(RAW_EXT, *raw_ext == b.raw_ext);
    out
}

/// `writes` applied to `before` give `after` outside the slides' free keys.
fn check(before: &Presentation, after: &Presentation, writes: &[Write]) -> Result<(), ExtrasError> {
    let values: BTreeMap<String, Value> = writes.iter().cloned().collect();
    let mut p = overlay(before, &values).into_owned();
    // Sections are the rebuild's to derive from the slides' `section` keys: what a step carries
    // here is their names and count, and the custom shows.
    let derived = !values.contains_key(SECTIONS);
    if derived {
        p.sections.clone_from(&after.sections);
    }
    if let Some(part) = outside_differs(&p, after).first() {
        return Err(ExtrasError::NotTotal((*part).to_owned()));
    }
    let earlier: HashMap<SlideId, &Arc<Slide>> = before.slides.iter().map(|s| (s.id, s)).collect();
    for s in &after.slides {
        let mut b = earlier.get(&s.id).map_or_else(|| Slide { id: s.id, ..Slide::default() }, |b| Slide::clone(b));
        apply_slide(&mut b, &values);
        if b.animations != s.animations {
            return Err(ExtrasError::NotTotal(slide_key(s.id, TIMING)));
        }
        if b.comments != s.comments {
            return Err(ExtrasError::NotTotal(slide_key(s.id, COMMENTS)));
        }
        if SlideKeep::of(&b) != SlideKeep::of(s) {
            return Err(ExtrasError::NotTotal(slide_key(s.id, SLIDE_KEEP)));
        }
    }
    Ok(())
}

/// The file with a replica's presentation-level `extras` over it: the file itself while no step
/// wrote one, else an overlay decoded once per change of `extras` and kept in the replica.
pub enum Based<'a> {
    File(&'a Presentation),
    Stepped(Arc<Presentation>),
}

impl std::ops::Deref for Based<'_> {
    type Target = Presentation;
    fn deref(&self) -> &Presentation {
        match self {
            Based::File(p) => p,
            Based::Stepped(p) => p,
        }
    }
}

/// [`overlay`] of `doc`'s values on `base`, cached in `doc` (review I5).
#[must_use]
pub fn based<'a>(base: &'a Presentation, doc: &crate::doc::DeckDoc) -> Based<'a> {
    if !has_deck_keys(doc.extras()) {
        return Based::File(base);
    }
    // Bytes fetched since change what a media value reads as.
    let key = (std::ptr::from_ref(base) as usize, doc.extras_rev() ^ (crate::blob::generation() << 32));
    let mut cache = doc.based.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((addr, rev, p)) = cache.as_ref()
        && (*addr, *rev) == key
    {
        return Based::Stepped(Arc::clone(p));
    }
    let p = Arc::new(overlay(base, doc.extras()).into_owned());
    *cache = Some((key.0, key.1, Arc::clone(&p)));
    Based::Stepped(p)
}

/// What differs between two decks as the room shows them (text runs merged, as a text body
/// reads back from the replica; animations of shapes that are gone dropped), named for the log; `None` when they are the same. `next_id`
/// and the id block are allocation state.
#[must_use]
pub fn deck_differs(a: &Presentation, b: &Presentation) -> Option<String> {
    if let Some(part) = outside_differs(a, b).first() {
        return Some((*part).to_owned());
    }
    if a.slides.len() != b.slides.len() {
        return Some("the slides".to_owned());
    }
    for (x, y) in a.slides.iter().zip(&b.slides) {
        if Arc::ptr_eq(x, y) || x == y {
            continue;
        }
        if normalized(x) != normalized(y) {
            return Some(format!("slide {}", y.id));
        }
    }
    None
}

/// `s` with every text body's runs merged.
fn normalized(s: &Slide) -> Slide {
    fn shapes(list: &mut [deckcraft_model::Shape], depth: usize) {
        if depth > 64 {
            return;
        }
        for sh in list {
            if let Some(t) = sh.text.as_mut() {
                t.paragraphs.iter_mut().for_each(deckcraft_model::Paragraph::normalize);
            }
            if let Some(ch) = sh.children_mut() {
                shapes(ch, depth + 1);
            }
        }
    }
    let mut s = s.clone();
    s.notes.paragraphs.iter_mut().for_each(deckcraft_model::Paragraph::normalize);
    shapes(&mut s.shapes, 0);
    // An animation whose shape is gone (a command that replaced the shape left it): every
    // rebuild drops it through the delete routine, and the holder's slide is landed from the
    // replica after its step.
    let mut ids = BTreeSet::new();
    deckcraft_model::walk(&s.shapes, &mut |sh, _| {
        ids.insert(sh.id);
    });
    s.animations.retain(|a| ids.contains(&a.shape));
    s
}

/// Whether `after` dropped a media item `before` had (the room keeps it: the holder resyncs).
#[must_use]
pub fn drops_media(before: &Presentation, after: &Presentation) -> bool {
    before.media.iter().any(|m| !after.media.iter().any(|x| x.id == m.id))
}

/// Whether `values` hold any presentation-level key.
#[must_use]
pub fn has_deck_keys(values: &BTreeMap<String, Value>) -> bool {
    values.keys().any(|k| deck_level(k))
}

/// `base` with every presentation-level value of `values` over it, in canonical order; the
/// slides are left as they are ([`apply_slide`] takes a slide's). A value that does not read is
/// left out (logged), so the file's part stands for it. Borrowed when there is nothing to apply.
#[must_use]
pub fn overlay<'a>(base: &'a Presentation, values: &BTreeMap<String, Value>) -> Cow<'a, Presentation> {
    if !has_deck_keys(values) {
        return Cow::Borrowed(base);
    }
    let mut p = base.clone();
    let mut master_order = None;
    let mut media_order = None;
    for (k, v) in values.iter().filter(|(k, _)| deck_level(k)) {
        match k.as_str() {
            MASTER_ORDER => master_order = read::<Vec<u32>>(k, v),
            MEDIA_ORDER => media_order = read::<Vec<u32>>(k, v),
            _ => apply_deck(&mut p, k, v),
        }
    }
    if let Some(order) = master_order {
        p.masters = reorder(std::mem::take(&mut p.masters), &order, |m| m.id.0);
    }
    if let Some(order) = media_order {
        p.media = reorder(std::mem::take(&mut p.media), &order, |m| m.id.0);
    }
    Cow::Owned(p)
}

/// `items` in `order`; an item the order does not name (a concurrent step added it) follows, in
/// the order it had, so nothing is lost.
fn reorder<T>(items: Vec<T>, order: &[u32], id: impl Fn(&T) -> u32) -> Vec<T> {
    let mut by: BTreeMap<u32, T> = BTreeMap::new();
    let mut rest = Vec::new();
    let named: BTreeSet<u32> = order.iter().copied().collect();
    for it in items {
        let i = id(&it);
        if named.contains(&i) && !by.contains_key(&i) {
            by.insert(i, it);
        } else {
            rest.push(it);
        }
    }
    let mut out: Vec<T> = order.iter().filter_map(|i| by.remove(i)).collect();
    out.extend(rest);
    out
}

/// One presentation-level value on `p`.
fn apply_deck(p: &mut Presentation, key: &str, v: &Value) {
    fn set<T: DeserializeOwned>(slot: &mut T, key: &str, v: &Value) {
        if let Some(x) = read(key, v) {
            *slot = x;
        }
    }
    match key {
        SIZE => {
            if let Some(s) = read::<Sizes>(key, v)
                .filter(|s| [s.slide.width, s.slide.height, s.notes.width, s.notes.height].iter().all(|f| f.is_finite() && *f > 0.0))
            {
                p.slide_size = s.slide;
                p.notes_size = s.notes;
            }
        }
        NOTES_MASTER => {
            if let Some(m) = read::<Option<Master>>(key, v) {
                p.notes_master = m.map(Arc::new);
            }
        }
        HANDOUT_MASTER => {
            if let Some(m) = read::<Option<Master>>(key, v) {
                p.handout_master = m.map(Arc::new);
            }
        }
        SHOW => set(&mut p.show, key, v),
        HEADER_FOOTER => set(&mut p.header_footer, key, v),
        PROPS => set(&mut p.props, key, v),
        TEXT_STYLE => set(&mut p.default_text_style, key, v),
        FIRST_NUMBER => set(&mut p.first_slide_number, key, v),
        FONTS => set(&mut p.embedded_fonts, key, v),
        TABLE_STYLES => set(&mut p.table_styles, key, v),
        TAGS => set(&mut p.tags, key, v),
        KEPT => set(&mut p.kept_parts, key, v),
        GUIDES => set(&mut p.guides, key, v),
        RAW_EXT => set(&mut p.raw_ext, key, v),
        SECTIONS => set(&mut p.sections, key, v),
        CUSTOM_SHOWS => set(&mut p.custom_shows, key, v),
        k if k.starts_with(MASTER) => {
            let Some(id) = parse_key(&k[MASTER.len()..]) else {
                log::warn!("deckcraft-live: extras key {k} names no master");
                return;
            };
            if v.is_null() {
                p.masters.retain(|m| m.id.0 != id);
            } else if let Some(m) = read::<Master>(key, v).filter(|m| m.id.0 == id) {
                match p.masters.iter_mut().find(|x| x.id.0 == id) {
                    Some(slot) => *slot = Arc::new(m),
                    None => p.masters.push(Arc::new(m)),
                }
            }
        }
        k if k.starts_with(MEDIA) => {
            let Some(id) = parse_key(&k[MEDIA.len()..]) else {
                log::warn!("deckcraft-live: extras key {k} names no media item");
                return;
            };
            if v.is_null() {
                p.media.retain(|m| m.id.0 != id);
            } else if let Some(m) = media_of(key, v).filter(|m| m.id.0 == id) {
                match p.media.iter_mut().find(|x| x.id.0 == id) {
                    Some(slot) => *slot = m,
                    None => p.media.push(m),
                }
            }
        }
        other => log::warn!("deckcraft-live: unknown extras key {other}; left out"),
    }
}

/// Slide `s` with its own `extras` values over it (animations, comments, kept parts).
pub fn apply_slide(s: &mut Slide, values: &BTreeMap<String, Value>) {
    let prefix = format!("{SLIDE}{}/", id_key(s.id.0));
    for (k, v) in values.range(prefix.clone()..).take_while(|(k, _)| k.starts_with(&prefix)) {
        let Some((_, part)) = slide_part(k) else { continue };
        match part {
            TIMING => {
                if let Some(a) = read(k, v) {
                    s.animations = a;
                }
            }
            COMMENTS => {
                if let Some(c) = read(k, v) {
                    s.comments = c;
                }
            }
            SLIDE_KEEP => {
                if let Some(keep) = read::<SlideKeep>(k, v) {
                    s.tags = keep.tags;
                    s.raw_ext = keep.raw_ext;
                    s.has_notes_slide = keep.has_notes;
                }
            }
            other => log::warn!("deckcraft-live: unknown slide extras part {other}; left out"),
        }
    }
}

/// Whether any of `values` is a slide's own (so its slide is rebuilt).
#[must_use]
pub fn slides_named<'a>(keys: impl IntoIterator<Item = &'a String>) -> BTreeSet<SlideId> {
    keys.into_iter().filter_map(|k| slide_part(k).map(|(id, _)| id)).collect()
}

/// Whether any key is presentation-level.
#[must_use]
pub fn any_deck_level<'a>(keys: impl IntoIterator<Item = &'a String>) -> bool {
    keys.into_iter().any(|k| deck_level(k))
}

/// The writes as planned writes of JSON text.
#[must_use]
pub fn planned(writes: &[Write]) -> Vec<crate::split::PlannedWrite> {
    writes.iter().map(|(key, v)| crate::split::PlannedWrite::SetExtra { key: key.clone(), text: v.to_string() }).collect()
}

#[cfg(test)]
mod tests {
    use deckcraft_model::{Master, MasterId, MediaId, MediaItem, Presentation, Size, Slide, SlideId};
    use serde_json::Value;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use super::*;

    fn deck() -> Presentation {
        Presentation {
            masters: vec![Arc::new(Master { id: MasterId(1), name: "Office".into(), ..Master::default() })],
            slides: vec![Arc::new(Slide { id: SlideId(256), ..Slide::default() })],
            ..Presentation::default()
        }
    }

    fn values(w: &[Write]) -> BTreeMap<String, Value> {
        w.iter().cloned().collect()
    }

    #[test]
    fn nothing_changed_writes_nothing() {
        let p = deck();
        assert!(diff(&p, &p.clone()).expect("diff").is_empty());
    }

    #[test]
    fn size_master_and_media_round_trip() {
        let before = deck();
        let mut after = before.clone();
        after.slide_size = Size::new(720.0, 540.0);
        let mut m = (*after.masters[0]).clone();
        m.name = "Studio".into();
        after.masters[0] = Arc::new(m);
        after.masters.push(Arc::new(Master { id: MasterId(9), name: "Second".into(), ..Master::default() }));
        after.media.push(MediaItem {
            id: MediaId(5),
            name: "a.png".into(),
            content_type: "image/png".into(),
            data: Arc::new(vec![1, 2, 3, 250]),
            link: None,
        });
        let w = diff(&before, &after).expect("diff");
        let keys: Vec<&str> = w.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.ends_with(&[MASTER_ORDER, MEDIA_ORDER]), "order keys last: {keys:?}");
        let got = overlay(&before, &values(&w)).into_owned();
        assert!(got.slide_size == after.slide_size && got.masters == after.masters, "size and masters land");
        assert!(got.media.len() == 1 && *got.media[0].data == vec![1, 2, 3, 250], "the bytes land");
    }

    #[test]
    fn a_removed_master_is_a_null_value_and_a_new_order() {
        let mut before = deck();
        before.masters.push(Arc::new(Master { id: MasterId(2), ..Master::default() }));
        let mut after = before.clone();
        after.masters.remove(0);
        let w = diff(&before, &after).expect("diff");
        assert!(w.iter().any(|(k, v)| k == &format!("{MASTER}1") && v.is_null()), "{w:?}");
        assert!(overlay(&before, &values(&w)).masters.iter().map(|m| m.id.0).eq([2]));
    }

    #[test]
    fn a_slides_animations_comments_and_keep_round_trip() {
        let before = deck();
        let mut after = before.clone();
        let mut s = (*after.slides[0]).clone();
        s.tags = vec![("a".into(), "b".into())];
        s.has_notes_slide = true;
        s.comments.push(deckcraft_model::Comment::default());
        after.slides[0] = Arc::new(s);
        let w = diff(&before, &after).expect("diff");
        let mut slide = (*before.slides[0]).clone();
        apply_slide(&mut slide, &values(&w));
        assert!(slide == *after.slides[0], "the slide's parts land");
    }

    #[test]
    fn junk_keeps_the_files_value() {
        let before = deck();
        let mut v = BTreeMap::new();
        v.insert(SIZE.to_owned(), serde_json::json!({"slide": "wide"}));
        v.insert(format!("{MASTER}1"), serde_json::json!(42));
        let got = overlay(&before, &v);
        assert!(got.slide_size == before.slide_size && got.masters == before.masters);
    }

    #[test]
    fn an_order_that_misses_an_item_keeps_it() {
        let got = reorder(vec![1u32, 2, 3], &[3, 1], |x| *x);
        assert_eq!(got, vec![3, 1, 2]);
    }
}
