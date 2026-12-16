//! The `deckcraft` yrs schema (revision [`SCHEMA_REV`]): root and key names, ids in map keys, the relay schema string and
//! the size limits.
//!
//! ```text
//! "meta"    YMap   "base": sha256 hex of the base bytes
//! "slides"  YMap   slide id (base 36) -> YMap:
//!     "pos" order key, "del", "delBy", "layout", "hidden", "name", "transition", "background",
//!     "colorMap", "showMaster", "notes" (YText), "notesBody" (the notes' BodyProps and list style),
//!     "section" (the index of the presentation section the slide is in, written with every
//!     `pos` in a deck with sections; absent: where the base put it)
//! "shapes"  YMap   shape id (base 36) -> YMap:
//!     "slide", "parent" (0 at slide level), "z" order key among siblings, "del", "delBy", "kind"
//!     (a group's without its children), "xfrm", "geom", "ph", "fill", "line", "effects", "style",
//!     "name", "hidden", "locked", "textBox", "descr", "title", "decorative", "click", "hover",
//!     "body" (the text body's BodyProps and list style), "text" (YText), "keep"
//! "extras"  YMap   key -> JSON text: what a step changed outside slides' and shapes' keys
//!     (theme, masters and layouts, slide size, media, a slide's animations and comments...),
//!     last writer wins, written only under the room's step lock ([`crate::extras`])
//! ```
//!
//! JSON values are the model's serde form. Entries are never removed: a deleted slide or shape is
//! a tombstone (`del: true`, `delBy` the deleter's uid). Every shape entry has its `text` YText
//! from the seed or `put_shape` on, empty when the shape has no text body; whether it has one is
//! read from `body` (Ruling D26 as amended in L3 fix round 1), so no two peers ever create the
//! YText concurrently. `keep` (tags, `raw_ext`, SmartArt `diagram`) is written at the seed and for
//! new shapes and never edited live (Ruling D25). A key holding a value that does not read is
//! ignored (logged) and the rebuild uses the base's value.

pub const META: &str = "meta";
pub const SLIDES: &str = "slides";
pub const SHAPES: &str = "shapes";
/// The steps' root ([`crate::extras`]): the file is the truth for a key until the key exists.
pub const EXTRAS: &str = "extras";

pub const META_BASE: &str = "base";

pub const POS: &str = "pos";
pub const DEL: &str = "del";
pub const DEL_BY: &str = "delBy";
pub const LAYOUT: &str = "layout";
pub const HIDDEN: &str = "hidden";
pub const NAME: &str = "name";
pub const TRANSITION: &str = "transition";
pub const BACKGROUND: &str = "background";
pub const COLOR_MAP: &str = "colorMap";
pub const SHOW_MASTER: &str = "showMaster";
pub const NOTES: &str = "notes";
pub const NOTES_BODY: &str = "notesBody";
pub const SECTION: &str = "section";

pub const SLIDE: &str = "slide";
pub const PARENT: &str = "parent";
pub const Z: &str = "z";
pub const KIND: &str = "kind";
pub const XFRM: &str = "xfrm";
pub const GEOM: &str = "geom";
pub const PH: &str = "ph";
pub const FILL: &str = "fill";
pub const LINE: &str = "line";
pub const EFFECTS: &str = "effects";
pub const STYLE: &str = "style";
pub const LOCKED: &str = "locked";
pub const TEXT_BOX: &str = "textBox";
pub const DESCR: &str = "descr";
pub const TITLE: &str = "title";
pub const DECORATIVE: &str = "decorative";
pub const CLICK: &str = "click";
pub const HOVER: &str = "hover";
pub const BODY: &str = "body";
pub const TEXT: &str = "text";
pub const KEEP: &str = "keep";

/// A slide's latest-wins JSON keys (everything but `pos`, `del`, `delBy`, `layout` and `notes`).
/// `section` is not a field of the slide: the rebuild reads it for the deck's sections
/// ([`crate::sections`]).
pub const SLIDE_FIELDS: [&str; 8] = [BACKGROUND, COLOR_MAP, HIDDEN, NAME, NOTES_BODY, SECTION, SHOW_MASTER, TRANSITION];
/// A shape's latest-wins JSON keys (everything but `slide`, `parent`, `z`, `del`, `delBy` and
/// `text`).
pub const SHAPE_FIELDS: [&str; 19] =
    [BODY, CLICK, DECORATIVE, DESCR, EFFECTS, FILL, GEOM, HIDDEN, HOVER, KEEP, KIND, LINE, LOCKED, NAME, PH, STYLE, TEXT_BOX, TITLE, XFRM];

/// The largest seed a room takes, in encoded state bytes (Ruling D9).
pub const MAX_SEED_BYTES: usize = 8 * 1024 * 1024;
/// The planned content of one update at most (Ruling D10); the relay frame is 1 MiB.
pub const UPDATE_BUDGET: usize = 640 * 1024;

/// The revision of the `deckcraft` schema. Raise it with every change of what a replica holds or
/// how the rebuild reads it: the relay pins a room to the whole schema string, so a peer or a
/// worker built before the change never joins a room of a build after it, whatever
/// `DECKCRAFT_LIVE_BUILD` both were given (the live build id is pinned by hand across releases).
///
/// 1: M1 (L1-L8). 2: lane D0: the slide keys `notesBody` and `section`, a shape's `parent`
/// written live (group, ungroup), sections and custom shows derived by the rebuild. 3: lane D1:
/// the `extras` root of exclusive steps ([`crate::extras`], whose value shapes are
/// [`crate::extras::EXTRAS_FORMAT`] 1). 4: the seed gives a shape whose id an earlier slide
/// already uses a fresh id ([`crate::seed::unique_shape_ids`]), so a file that numbers shapes per
/// slide seeds every slide's shapes; a build before it seeds the same bytes to other entries.
///
/// Comment ids and @mentions (MN1) changed what a slide's comments value holds but did not raise
/// it: the relay types `deckcraft/3` and `deckcraft/4` rooms only (room roots, the old-editor gate
/// and the step-content check, collab-craft `shadow.rs`), so revision 5 would need a relay
/// release. Builds with and without mentions are kept apart by the live build id instead
/// (`DECKCRAFT_LIVE_BUILD`, prod `d1mn1` after `d1fix4`): the relay pins a room to the whole
/// string, and the web build, the worker and the desktop release must all carry the new id.
pub const SCHEMA_REV: u32 = 4;

/// The literal start of this revision's schema string, `deckcraft/<SCHEMA_REV>_`. The release
/// workflow greps the desktop binaries for it (`.github/workflows/udincraft-release.yml`), so it
/// stays a literal in the binary: change it together with [`SCHEMA_REV`] and the workflow (unit
/// tests check all three agree).
pub const SCHEMA_PREFIX: &str = "deckcraft/4_";

/// The relay's schema string for this build: `deckcraft/<SCHEMA_REV>_<build>` (Ruling D1).
/// `<build>` is the compile-time `DECKCRAFT_LIVE_BUILD` (ASCII letters and digits, at most 40),
/// else the crate version, so a room never mixes schema revisions or builds.
#[must_use]
pub fn schema() -> String {
    format!("{SCHEMA_PREFIX}{}", build())
}

/// The schema string of revision `rev` for this build (an earlier revision is what a build
/// before it sends; tests use it).
#[must_use]
pub fn schema_for(rev: u32) -> String {
    if rev == SCHEMA_REV { schema() } else { format!("deckcraft/{rev}_{}", build()) }
}

/// The compile-time `DECKCRAFT_LIVE_BUILD`, kept in the binary as a literal. With the id only in
/// [`build`], an optimised build may fold a short id into immediate values, and the release
/// workflow, which greps the desktop binaries for the id, then refuses a correct build.
#[used]
static LIVE_BUILD: &str = match option_env!("DECKCRAFT_LIVE_BUILD") {
    Some(id) => id,
    None => "",
};

/// The `<build>` part of the schema string.
fn build() -> String {
    let build: String = std::hint::black_box(LIVE_BUILD).chars().filter(char::is_ascii_alphanumeric).take(40).collect();
    if build.is_empty() { env!("CARGO_PKG_VERSION").to_owned() } else { build }
}

/// An id as a map key: lowercase base 36.
#[must_use]
pub fn id_key(id: u32) -> String {
    if id == 0 {
        return "0".to_owned();
    }
    let mut n = id;
    let mut out = Vec::new();
    while n > 0 {
        let d = n % 36;
        out.push(char::from_digit(d, 36).unwrap_or('0'));
        n /= 36;
    }
    out.iter().rev().collect()
}

/// A map key as an id: lowercase base 36 only, canonical (no leading zero), within `u32`.
#[must_use]
pub fn parse_key(key: &str) -> Option<u32> {
    if key.is_empty()
        || key.len() > 7
        || (key.len() > 1 && key.starts_with('0'))
        || !key.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
    {
        return None;
    }
    u32::from_str_radix(key, 36).ok()
}

/// Lowercase hex.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// 32 bytes from 64 hex digits.
#[must_use]
pub fn unhex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}
