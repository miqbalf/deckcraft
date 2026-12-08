//! The one integration test binary of `deckcraft-live`; modules sit beside this file.
#[cfg(feature = "native-hub")]
mod desktop;
mod doc;
mod free;
mod gate;
mod hold;
mod order;
mod presence;
mod reconnect;
#[cfg(feature = "native-hub")]
mod relay;
mod retry_m1;
mod shared_ids;
mod shared_ids_review;
mod steps;
mod support;
mod sweep;
mod text;
mod tomb;
mod trace;
mod unblock;
mod undo;
mod wire;
