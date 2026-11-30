# Clipboard fixtures (W8)

HTML that other programs put on the clipboard, for DeckCraft's paste importer
(`crates/engine/src/cmd/richclip_tests.rs`).

| File | Source | Licence |
|---|---|---|
| `onlyoffice/` | Live ONLYOFFICE Docs 10.0 copy of a document we made (CP-W0 probe), copied unchanged from craft-libs `crates/html/tests/fixtures/clipboard/onlyoffice/` (branch `fixtures/clipboard-samples` 2e3d5a4, also on `feat/html-clipboard-paste-fork`) | our own content |
| `google-docs/lists.copy.html` | Mr0grog/google-docs-to-markdown `test/fixtures/lists.copy.html` at 08cb4c3f (via the same craft-libs fixtures) | BSD-3-Clause, `google-docs/LICENSE` |
| `word/word-bullets.html`, `word/word-styles.html` | Word 15 CF_HTML captures from ChristopherVR/ooxml at b120499f (via the same craft-libs fixtures) | Apache-2.0, `word/LICENSE`, `word/NOTICE` |
| `libreoffice/lo24.2-convert-embedimages.html` | LibreOffice 24.2 HTML export (EmbedImages) of our own `sample.docx` (CP-W0 probe; a proxy, not a live clipboard) | our own content |
| `own/powerpoint-shaped.html` | **Hand-written** by us (W8) in the shape publicly documented for Office's CF_HTML (header, `StartFragment` comments, `mso-*` styles, a `file:///…/clip_image002.png` picture). Not a capture: no PowerPoint copy was available | our own work |
| `own/google-slides-shaped.html` | **Hand-written** by us (W8) in the shape of the Google Docs captures above (`docs-internal-guid` wrapper, per-span CSS, `aria-level` lists), which Google Slides text copies share. Not a capture | our own work |

The CP-W0 report (`docs/superpowers/livepaste/CP-W0-report.md` in craft-office-nextcloud)
says how the captures were made.
