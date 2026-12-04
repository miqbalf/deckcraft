//! The relay's "retry" refusal in a random mix of M1 (pre-D0) commands only: the evidence for
//! whether the divergence of `unblock::random_mix_with_retry_refusals_converges` predates lane D0
//! (D0 round-2 review R2-1). It runs the same harness on any branch that has
//! `DeckDoc::pending_debug`. Ignored: it diverges, and the fix belongs to collab-craft (lane R1).

use deckcraft_model::ShapeId;
use serde_json::json;

use crate::support::{P, Rng, Room, basic, seeds_or};

/// One random M1 command on a random slide: move, delete, typing, new slide, slide delete, undo.
fn m1_step(p: &mut P, rng: &mut Rng) -> &'static str {
    let doc = p.doc();
    let k = rng.below(doc.slides.len());
    let _ = p.run("text.exit", json!({}));
    let _ = p.run("slide.go", json!({"index": k}));
    let top: Vec<ShapeId> = doc.slides[k].shapes.iter().map(|x| x.id).collect();
    let pick = |rng: &mut Rng| top.get(rng.below(top.len().max(1))).copied();
    match rng.below(7) {
        0 | 1 => match pick(rng) {
            Some(x) => {
                let _ = p.run("shape.move", json!({"ids": [x.0], "dx": 10.0}));
                "shape.move"
            }
            None => "none",
        },
        2 => match pick(rng) {
            Some(x) => {
                let _ = p.run("text.edit", json!({"id": x.0}));
                let _ = p.run("text.insert", json!({"text": "z"}));
                let _ = p.run("text.exit", json!({}));
                "text.insert"
            }
            None => "none",
        },
        3 => {
            let _ = p.run("slide.new", json!({"layout": "titleOnly", "title": format!("n{}", rng.below(1000))}));
            "slide.new"
        }
        4 if doc.slides.len() > 3 => {
            let _ = p.run("slide.delete", json!({"index": k}));
            "slide.delete"
        }
        5 => {
            let _ = p.run("edit.undo", json!({}));
            "edit.undo"
        }
        _ => match pick(rng) {
            Some(x) => {
                let _ = p.run("edit.delete", json!({"ids": [x.0]}));
                "edit.delete"
            }
            None => "none",
        },
    }
}

#[test]
#[ignore = "diverges: a peer's edits after a retry refusal never reach the others (collab-craft, lane R1)"]
fn m1_mix_with_retry_refusals_converges() {
    let mut refusals = 0;
    for seed in seeds_or(&[1]) {
        let mut r = Room::new(basic(), 3, 300 + seed);
        let mut rng = Rng(seed);
        for _round in 0..20 {
            if rng.below(6) == 2 {
                r.relay.refuse_next_submits(1);
                refusals += 1;
            }
            for p in &mut r.peers {
                m1_step(p, &mut rng);
            }
            if rng.below(100) < 60 {
                r.pump_all();
            } else {
                r.settle();
            }
        }
        let mut same = false;
        for _ in 0..30 {
            r.settle();
            let first = r.peers[0].doc();
            same = r.peers.iter().all(|p| *p.doc() == *first);
            if same {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
            r.tick(2_000);
        }
        if !same {
            let state: Vec<String> = r
                .peers
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let rep = p.live.replica().map(|d| d.pending_debug()).unwrap_or_default();
                    format!(
                        "peer {i} space={} unconfirmed={} slides={:?}\n  {rep}",
                        p.space(),
                        p.live.core().live().unconfirmed_edits(),
                        p.slide_ids().iter().map(|s| s.0).collect::<Vec<_>>()
                    )
                })
                .collect();
            panic!("seed {seed}: the peers differ after {refusals} refusals (relay seq {})\n{}", r.relay.seq(), state.join("\n"));
        }
    }
}
