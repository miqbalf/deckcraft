//! Sections and custom shows while slides are added, removed and moved live (lane D0).
//!
//! The room shares no section structure: names and count stay the base's (the `section.*`
//! commands stay refused). What changes live is which section each slide is in, as the engine's
//! slide commands decide it (a new or moved slide joins the section of the slide before it). Each
//! slide whose section the room must know carries it in its `section` key; every other slide is
//! where the base put it. The rebuild walks the slides in order and never lets a slide sit in an
//! earlier section than the one before it, so concurrent moves still leave each section one run
//! of slides in deck order, as PowerPoint requires.
//!
//! Custom shows keep the base's lists, less the slides that are gone (as `slide.delete` leaves
//! them); a slide brought back is in them again.
//!
//! Only a deck whose sections are consistent (every slide in exactly one section, the sections
//! running in deck order) takes slide changes live; on any other deck they stay refused.

use std::collections::{HashMap, HashSet};

use deckcraft_model::{CustomShow, Presentation, Section, SlideId};

/// Whether `p`'s sections take slide changes live: none at all, or every slide in exactly one
/// section and the sections, in order, listing the slides in deck order.
#[must_use]
pub fn consistent(p: &Presentation) -> bool {
    if p.sections.is_empty() {
        return true;
    }
    let listed = p.sections.iter().flat_map(|s| s.slides.iter().copied());
    listed.eq(p.slides.iter().map(|s| s.id))
}

/// Each slide's section index in `p` (sections assumed consistent).
#[must_use]
pub fn index_of(p: &Presentation) -> HashMap<SlideId, usize> {
    p.sections.iter().enumerate().flat_map(|(i, s)| s.slides.iter().map(move |id| (*id, i))).collect()
}

/// The sections and custom shows of the deck with the slides `order`, over `base`. `key` is a
/// slide's `section` key when it has a good one (an index into the base's sections).
/// `stepped`: the sections are a step's ([`crate::extras::SECTIONS`]), which lists the slides as
/// that step left them, so they are taken as consistent.
#[must_use]
pub fn derive(base: &Presentation, order: &[SlideId], stepped: bool, key: impl Fn(SlideId) -> Option<usize>) -> (Vec<Section>, Vec<CustomShow>) {
    let alive: HashSet<SlideId> = order.iter().copied().collect();
    let shows = base
        .custom_shows
        .iter()
        .map(|c| CustomShow { name: c.name.clone(), slides: c.slides.iter().copied().filter(|id| alive.contains(id)).collect() })
        .collect();
    if base.sections.is_empty() || !(stepped || consistent(base)) {
        // Nothing moves live in such a deck (the net refuses it): the base's, less what is gone.
        let sections = base
            .sections
            .iter()
            .map(|s| Section { name: s.name.clone(), slides: s.slides.iter().copied().filter(|id| alive.contains(id)).collect() })
            .collect();
        return (sections, shows);
    }
    let n = base.sections.len();
    let based = index_of(base);
    let mut sections: Vec<Section> = base.sections.iter().map(|s| Section { name: s.name.clone(), slides: Vec::new() }).collect();
    let mut cur = 0usize;
    for id in order {
        // A slide with no key: where the base put it; a new one: with the slide before it.
        let want = key(*id).filter(|i| *i < n).or_else(|| based.get(id).copied()).unwrap_or(cur);
        cur = want.max(cur);
        if let Some(s) = sections.get_mut(cur) {
            s.slides.push(*id);
        }
    }
    (sections, shows)
}

/// The custom shows of `before` less the slides `after` no longer has.
#[must_use]
pub fn shows_less_gone(before: &Presentation, after: &Presentation) -> Vec<CustomShow> {
    let alive: HashSet<SlideId> = after.slides.iter().map(|s| s.id).collect();
    before
        .custom_shows
        .iter()
        .map(|c| CustomShow { name: c.name.clone(), slides: c.slides.iter().copied().filter(|id| alive.contains(id)).collect() })
        .collect()
}

/// Whether the change of sections and custom shows from `before` to `after` is one the room
/// shares: the same sections (names, count), consistent on both sides, and custom shows that only
/// lost slides that are gone.
#[must_use]
pub fn shared_change(before: &Presentation, after: &Presentation) -> bool {
    let same_names = before.sections.len() == after.sections.len() && before.sections.iter().zip(&after.sections).all(|(a, b)| a.name == b.name);
    let sections_ok = before.sections == after.sections || (same_names && consistent(before) && consistent(after));
    sections_ok && after.custom_shows == shows_less_gone(before, after)
}
