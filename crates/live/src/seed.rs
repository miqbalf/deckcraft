//! What a room is seeded from: the base bytes' sha256 and the deck they import to.
//!
//! The seed itself is [`DeckDoc::seeded`](craft_collab::Replica::seeded): client 0, one
//! transaction, every slide and shape of the base with its keys sorted, one call per key. The
//! import is deterministic (D1), so peers opening the same bytes reach the same item ids.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use deckcraft_model::{Comment, LIVE_ID_BASE, Presentation, Shape, ShapeId, ShapeKind, Slide, walk};
use sha2::{Digest, Sha256};

use crate::doc::DeckSeed;

/// sha256 of the base bytes.
#[must_use]
pub fn base_sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

impl DeckSeed {
    /// The seed for `deck`, imported from `bytes`.
    #[must_use]
    pub fn new(bytes: &[u8], deck: Arc<Presentation>) -> DeckSeed {
        DeckSeed { base_sha256: base_sha256(bytes), deck }
    }
}

/// Give every slide shape an id no earlier slide's shape has, so the room's `shapes` root (keyed
/// by shape id across the deck, [`crate::schema`]) holds one entry per shape.
///
/// A `.pptx` numbers shapes per slide (`cNvPr@id`; PowerPoint and python-pptx start again at 2 on
/// every slide) and the import keeps those ids per slide. Seeded as they are, each slide's
/// entries overwrite the earlier slides' with the same id, and every slide but the last rebuilds
/// with almost no shapes (prod 2026-12-08). The first slide holding an id keeps it; a later
/// clash gets a fresh id above every id in the deck (below the live range), and that slide's
/// connector ends, animation targets and triggers, and comments follow it. A pure function of the
/// deck, so every peer and the worker, importing the same bytes, reach the same ids (D1).
///
/// A shape with a live-minted id (at or above [`LIVE_ID_BASE`]) gets a fresh id too. The seed
/// never meets one (the `.pptx` reader reassigns file ids that high), but the document service
/// runs this on the deck it rebuilt from a room before writing it: the `.pptx` writer would
/// otherwise give such a shape its slide's highest id plus one, which a later slide often
/// already holds, so every next live session would move ids again.
///
/// Returns false when the id space ran out (nothing usable to seed).
#[must_use]
pub fn unique_shape_ids(p: &mut Presentation) -> bool {
    // Live-minted ids are not counted: fresh ids stay below the live range.
    let mut top = if p.next_id < LIVE_ID_BASE { p.next_id } else { 0 };
    for s in &p.slides {
        walk(&s.shapes, &mut |sh, _| {
            if sh.id.0 < LIVE_ID_BASE {
                top = top.max(sh.id.0);
            }
        });
    }
    let mut next = top;
    let mut seen: HashSet<ShapeId> = HashSet::new();
    for slide in &mut p.slides {
        let mut clash = false;
        walk(&slide.shapes, &mut |sh, _| clash |= moves(&seen, sh.id));
        if clash {
            let s = Arc::make_mut(slide);
            let mut map = HashMap::new();
            if !reid_clashes(&mut s.shapes, &seen, &mut map, &mut next, 0) {
                return false;
            }
            remap_slide(s, &map);
        }
        walk(&slide.shapes, &mut |sh, _| {
            seen.insert(sh.id);
        });
    }
    p.next_id = next;
    true
}

/// Whether a shape gives up `id`: an earlier slide holds it, or a live peer minted it.
fn moves(seen: &HashSet<ShapeId>, id: ShapeId) -> bool {
    seen.contains(&id) || id.0 >= LIVE_ID_BASE
}

/// A fresh id for each shape of `shapes` that [`moves`], recorded in `map`.
fn reid_clashes(shapes: &mut [Shape], seen: &HashSet<ShapeId>, map: &mut HashMap<ShapeId, ShapeId>, next: &mut u32, depth: usize) -> bool {
    if depth > 64 {
        return true;
    }
    for sh in shapes {
        if moves(seen, sh.id) {
            // Like `Presentation::alloc_id` without a block: never into the live range.
            let Some(id) = (*next).max(1).checked_add(1).filter(|n| *n < LIVE_ID_BASE) else { return false };
            *next = id;
            map.insert(sh.id, ShapeId(id));
            sh.id = ShapeId(id);
        }
        if let ShapeKind::Group { children, .. } = &mut sh.kind
            && !reid_clashes(children, seen, map, next, depth + 1)
        {
            return false;
        }
    }
    true
}

/// Point what slide `s` says about its shapes at their new ids.
fn remap_slide(s: &mut Slide, map: &HashMap<ShapeId, ShapeId>) {
    let to = |id: ShapeId| map.get(&id).copied().unwrap_or(id);
    fn connectors(shapes: &mut [Shape], to: &dyn Fn(ShapeId) -> ShapeId, depth: usize) {
        if depth > 64 {
            return;
        }
        for sh in shapes {
            match &mut sh.kind {
                ShapeKind::Connector { start, end } => {
                    for e in [start, end] {
                        *e = e.map(|(id, site)| (to(id), site));
                    }
                }
                ShapeKind::Group { children, .. } => connectors(children, to, depth + 1),
                _ => {}
            }
        }
    }
    fn comments(cs: &mut [Comment], to: &dyn Fn(ShapeId) -> ShapeId, depth: usize) {
        if depth > 64 {
            return;
        }
        for c in cs {
            c.shape = c.shape.map(to);
            comments(&mut c.replies, to, depth + 1);
        }
    }
    connectors(&mut s.shapes, &to, 0);
    for a in &mut s.animations {
        a.shape = to(a.shape);
        a.trigger = a.trigger.map(to);
    }
    comments(&mut s.comments, &to, 0);
}
