//! New comment ids: a `{GUID}` the modern comment part keeps as the comment's id, so a comment
//! keeps it through saves and in a live room, and a page can link to it.

use std::hash::{BuildHasher as _, Hasher as _};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// 64 bits that differ between calls, windows and peers: the clock, a counter and the process's
/// random hasher keys (on the web, the page's random numbers).
fn noise(salt: u64) -> u64 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(salt);
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        h.write_u128(nanos);
    }
    #[cfg(target_arch = "wasm32")]
    {
        h.write_u64(js_sys::Date::now().to_bits());
        h.write_u64(js_sys::Math::random().to_bits());
        h.write_u64(js_sys::Math::random().to_bits());
    }
    h.finish()
}

/// A fresh comment id: an uppercase `{8-4-4-4-12}` GUID (version 4 layout).
#[must_use]
pub fn new_comment_id() -> String {
    let (a, b) = (noise(0x6d65_6e74), noise(0x636f_6d6d));
    let b = (b & 0x3FFF_FFFF_FFFF_FFFF) | 0x8000_0000_0000_0000;
    let a = (a & 0xFFFF_FFFF_FFFF_0FFF) | 0x0000_0000_0000_4000;
    format!("{{{:08X}-{:04X}-{:04X}-{:04X}-{:012X}}}", a >> 32, (a >> 16) & 0xFFFF, a & 0xFFFF, b >> 48, b & 0xFFFF_FFFF_FFFF)
}

#[cfg(test)]
mod tests {
    #[test]
    fn new_ids_differ_and_are_guids() {
        let ids: std::collections::HashSet<String> = (0..1000).map(|_| super::new_comment_id()).collect();
        assert_eq!(ids.len(), 1000);
        assert!(ids.iter().all(|id| deckcraft_model::is_comment_guid(id)));
    }
}
