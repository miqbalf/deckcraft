//! The browser's paste events, handed from the page to the window (W8).
//!
//! eframe reads only the text of a paste. The web host listens to the page's own `paste` event,
//! takes its HTML, text and picture files, and queues them here; the window turns the next one
//! into egui's paste event at the start of a frame ([`crate::SlideApp::raw_input_hook`]), so a
//! Ctrl+V and its paste arrive in the same batch, and keeps what the event carried for that paste.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// Everything one paste event carried.
#[derive(Clone, Debug, Default)]
pub struct PastePayload {
    /// `text/plain`, line ends as `\n`.
    pub text: String,
    /// `text/html`, when there was some.
    pub html: Option<String>,
    /// The picture files (a screenshot, a browser's Copy Image, Word's pictures), as read.
    pub pictures: Vec<Vec<u8>>,
    /// Stands in for a paste whose picture files are still being read: its key's frame takes it
    /// as that key's paste (so the key isn't run as a second paste), and the paste itself follows
    /// once the files are read.
    pub later: bool,
}

/// The paste events waiting for the window, oldest first.
#[derive(Clone, Default)]
pub struct BrowserPaste(Arc<Mutex<VecDeque<PastePayload>>>);

impl BrowserPaste {
    /// Queue one paste event's content.
    pub fn push(&self, paste: PastePayload) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push_back(paste);
    }

    /// Say that a paste is coming once its picture files are read (see [`PastePayload::later`]).
    pub fn announce(&self) {
        self.push(PastePayload { later: true, ..Default::default() });
    }

    /// The oldest paste waiting, if any.
    pub fn next(&self) -> Option<PastePayload> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).pop_front()
    }
}
