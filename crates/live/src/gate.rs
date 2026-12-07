//! The command gate while editing live. Every registered command id is in exactly one table:
//!
//! - [`FREE`]: changes what the room shares as it goes (text, shape geometry and look, shapes,
//!   z-order, slides, grouping, crop and corrections of pictures in the deck, playback options,
//!   speaker notes, slides of a deck with sections); runs now and is shared as free writes.
//! - [`LOCAL`]: changes nothing shared (selection, navigation, view, find, slide show, export,
//!   playback, queries, other windows and files, saving a copy: the room saves the file).
//! - [`HISTORY`]: `edit.undo` and `edit.redo`, owned by the live layer; a step when the command
//!   they take back was one.
//! - [`STEP`]: everything else that changes the deck (design, themes, slide size, masters and
//!   layouts, animations, comments, tables, charts, SmartArt, sections, guides, pictures, video
//!   and audio, ink, properties...). It runs as an exclusive step ([`crate::step`]): the room's
//!   step lock, the command run once on the whole deck, its change sent as one ordered op. Nothing
//!   is left out (owner decision, design section 12).
//!
//! An id in no table (a command added later) runs as a step: the step's check ([`crate::extras`],
//! the dry run in [`crate::app`]) refuses a change it cannot carry, never a silent loss. A test
//! checks the tables against the engine's command list.

/// Why a command is refused while the room takes no steps, as before steps existed (design 6.3).
pub const NOT_YET_TEXT: &str = "Not available while editing live yet";
/// The same for a command that adds media (Ruling D14).
pub const MEDIA_TEXT: &str = "Pictures, video and audio can't be added while editing live yet";

/// Which table an id is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Free,
    Local,
    History,
    Step,
    /// Not taken while editing live, with its own reason ([`OFF`], [`off_text`]).
    Off,
}

/// The table `id` is in; an unknown id is [`Class::Step`].
#[must_use]
pub fn class(id: &str) -> Class {
    if FREE.binary_search(&id).is_ok() {
        Class::Free
    } else if LOCAL.binary_search(&id).is_ok() {
        Class::Local
    } else if HISTORY.binary_search(&id).is_ok() {
        Class::History
    } else if OFF.binary_search(&id).is_ok() {
        Class::Off
    } else {
        Class::Step
    }
}

/// How many tables hold `id` (a test wants exactly one).
#[must_use]
pub fn tables_holding(id: &str) -> usize {
    tables().iter().filter(|t| t.binary_search(&id).is_ok()).count()
}

/// Every table, for the classification test.
#[must_use]
pub fn tables() -> [&'static [&'static str]; 5] {
    [FREE, LOCAL, HISTORY, STEP, OFF]
}

/// Why Revert is not taken while editing live: the file is the room's, and going back to it
/// would throw away every editor's changes (review M5).
pub const REVERT_LIVE_TEXT: &str =
    "Revert isn't available while editing live: the file is the room's. Leave the live session to go back to the saved file.";
/// Why accepting a compared change is not taken while editing live: it would bring in slide and
/// shape ids from another file that can meet the room's own (review M4).
pub const ACCEPT_LIVE_TEXT: &str = "Accepting compared changes isn't available while editing live. Leave the live session to accept them.";

/// Commands that are not taken while editing live, each with its own reason. Sorted.
pub const OFF: &[&str] = &["file.revert", "review.accept"];

/// The reason an [`OFF`] command gives.
#[must_use]
pub fn off_text(id: &str) -> &'static str {
    if id == "file.revert" { REVERT_LIVE_TEXT } else { ACCEPT_LIVE_TEXT }
}

/// Whether `id` adds media: refused with [`MEDIA_TEXT`] while the room takes no steps.
#[must_use]
pub fn was_media(id: &str) -> bool {
    MEDIA.binary_search(&id).is_ok()
}

/// The step's `kind` code for command `id`, for the text the other editors see ("{name} is
/// changing {what}…", [`crate::step::what_of`]).
#[must_use]
pub fn kind_of(id: &str) -> &'static str {
    let family = id.split('.').next().unwrap_or("");
    match (family, id) {
        (_, "insert.table") | ("table", _) | ("chart", _) | (_, "insert.chart") => "table",
        (_, "view.slideMaster" | "view.notesMaster" | "view.handoutMaster" | "handout.placeholders" | "notes.placeholders") => "design",
        ("design" | "master", _) => "design",
        ("comment" | "review", _) => "review",
        _ if was_media(id) || family == "picture" => "picture",
        _ => "document",
    }
}

/// Commands that may take longer than the usual lease (a large upload, a whole-deck pass): they
/// ask for the long one.
pub const SLOW: &[&str] = &[
    "design.applyIdea",
    "font.replace",
    "insert.audio",
    "insert.photoAlbum",
    "insert.photoAlbumEdit",
    "insert.video",
    "picture.artisticEffect",
    "picture.compress",
    "picture.removeBackground",
    "review.compare",
    "slide.reuse",
];

/// Whether `id` asks for the long lease.
#[must_use]
pub fn slow(id: &str) -> bool {
    SLOW.binary_search(&id).is_ok()
}

/// Undo and Redo: the live layer's own (Ruling D4).
pub const HISTORY: &[&str] = &["edit.redo", "edit.undo"];

/// Shared as they go (spec "Shared in the first cut", lane D0). Sorted.
pub const FREE: &[&str] = &[
    "arrange.align",
    "arrange.bringForward",
    "arrange.bringToFront",
    "arrange.distribute",
    "arrange.flipHorizontal",
    "arrange.flipVertical",
    "arrange.group",
    "arrange.nudge",
    "arrange.reorder",
    "arrange.rotateLeft",
    "arrange.rotateRight",
    "arrange.sendBackward",
    "arrange.sendToBack",
    "arrange.ungroup",
    "design.background",
    "design.hideBackgroundGraphics",
    "edit.cut",
    "edit.delete",
    "edit.duplicate",
    "edit.paste",
    "edit.pasteSpecial",
    "edit.pasteText",
    "format.align",
    "format.alignCenter",
    "format.alignLeft",
    "format.alignRight",
    "format.anchor",
    "format.autofit",
    "format.bold",
    "format.bullets",
    "format.caps",
    "format.case",
    "format.clear",
    "format.color",
    "format.columns",
    "format.direction",
    "format.font",
    "format.fontDialog",
    "format.grow",
    "format.highlight",
    "format.indent",
    "format.italic",
    "format.justify",
    "format.language",
    "format.languageAll",
    "format.lineSpacing",
    "format.margins",
    "format.numbering",
    "format.outdent",
    "format.painterApply",
    "format.paragraph",
    "format.paragraphDialog",
    "format.rtl",
    "format.shrink",
    "format.size",
    "format.spacing",
    "format.strikethrough",
    "format.subscript",
    "format.superscript",
    "format.tabs",
    "format.textOutline",
    "format.textShadow",
    "format.textTransparency",
    "format.textWarp",
    "format.underline",
    "format.wrap",
    "insert.actionButton",
    "insert.dateTime",
    "insert.hyperlink",
    "insert.slideNumber",
    "insert.symbol",
    "insert.textBox",
    "insert.wordArt",
    "media.options",
    "picture.adjust",
    "picture.crop",
    "picture.recolor",
    "picture.reset",
    "picture.style",
    "picture.transparentColor",
    "review.replaceWord",
    "review.spellingChange",
    "selection.hideAll",
    "selection.showAll",
    "shape.action",
    "shape.addPoint",
    "shape.adjust",
    "shape.altText",
    "shape.change",
    "shape.closePath",
    "shape.connect",
    "shape.deletePoint",
    "shape.deleteSegment",
    "shape.editPoints",
    "shape.effects",
    "shape.fill",
    "shape.flip",
    "shape.freeform",
    "shape.insert",
    "shape.line",
    "shape.lock",
    "shape.merge",
    "shape.move",
    "shape.moveHandle",
    "shape.movePoint",
    "shape.openPath",
    "shape.pointType",
    "shape.quickStyle",
    "shape.rename",
    "shape.resize",
    "shape.rotate",
    "shape.segmentType",
    "shape.setBounds",
    "shape.sizePosition",
    "shape.smoothCorners",
    "shape.visible",
    "slide.delete",
    "slide.duplicate",
    "slide.fromOutline",
    "slide.hide",
    "slide.layout",
    "slide.move",
    "slide.new",
    "slide.notes",
    "slide.rename",
    "slide.reset",
    "text.commit",
    "text.compose",
    "text.delete",
    "text.deleteSurrounding",
    "text.insert",
    "text.replace",
    "text.set",
    "transition.applyAll",
    "transition.options",
    "transition.set",
    "transition.timing",
];

/// Change nothing shared. Sorted.
pub const LOCAL: &[&str] = &[
    "animation.get",
    "animation.list",
    "animation.painter",
    "commands.list",
    "comment.list",
    "comment.next",
    "comment.prev",
    "design.ideas",
    "design.themes",
    "design.variants",
    "document.inspect",
    "edit.copy",
    "edit.deselect",
    "edit.select",
    "edit.selectAll",
    "file.adopt",
    "file.close",
    "file.export",
    "file.info",
    "file.new",
    "file.open",
    "file.openBytes",
    "file.recovery.discard",
    "file.recovery.list",
    "file.recovery.open",
    "file.recovery.save",
    "file.render",
    "file.save",
    "file.saveAs",
    "file.saveBytes",
    "file.saveTemplate",
    "file.templates",
    "font.add",
    "font.rescan",
    "font.used",
    "format.painter",
    "format.ruler",
    "format.state",
    "guide.list",
    "insert.icons",
    "media.gifPlay",
    "media.info",
    "media.pause",
    "media.play",
    "media.seek",
    "media.stop",
    "media.toggle",
    "picture.recolors",
    "picture.styles",
    "review.accessibility",
    "review.addToDictionary",
    "review.dictionary",
    "review.revisions",
    "review.spelling",
    "review.thesaurus",
    "selection.select",
    "shape.inspect",
    "shape.points",
    "shape.presets",
    "shape.setDefault",
    "shape.sites",
    "show.fromCurrent",
    "show.fromStart",
    "slide.actions",
    "slide.colorAt",
    "slide.first",
    "slide.go",
    "slide.inspect",
    "slide.last",
    "slide.next",
    "slide.previous",
    "slide.reuseList",
    "slide.selectRange",
    "slide.selectSlides",
    "smartArt.nodes",
    "table.selectCells",
    "text.autocorrect",
    "text.edit",
    "text.exit",
    "text.find",
    "text.get",
    "text.move",
    "text.select",
    "text.selectAll",
    "text.selectParagraph",
    "text.selectWord",
    "transition.list",
    "view.closeMaster",
    "window.next",
];

/// Run as exclusive steps. Sorted.
pub const STEP: &[&str] = &[
    "animation.add",
    "animation.clear",
    "animation.move",
    "animation.options",
    "animation.painterApply",
    "animation.remove",
    "animation.set",
    "animation.timing",
    "arrange.regroup",
    "chart.data",
    "chart.options",
    "chart.type",
    "comment.add",
    "comment.delete",
    "comment.reply",
    "comment.resolve",
    "design.applyIdea",
    "design.browseTheme",
    "design.colors",
    "design.effects",
    "design.fonts",
    "design.headerFooter",
    "design.slideSize",
    "design.theme",
    "design.variant",
    "draw.inkToShape",
    "file.properties",
    "font.replace",
    "guide.add",
    "guide.delete",
    "guide.move",
    "handout.placeholders",
    "insert.audio",
    "insert.chart",
    "insert.icon",
    "insert.photoAlbum",
    "insert.photoAlbumEdit",
    "insert.picture",
    "insert.smartArt",
    "insert.table",
    "insert.video",
    "insert.zoom",
    "master.deleteLayout",
    "master.insertLayout",
    "master.insertPlaceholder",
    "master.placeholders",
    "master.preserve",
    "master.renameLayout",
    "media.posterFrame",
    "notes.placeholders",
    "picture.artisticEffect",
    "picture.change",
    "picture.compress",
    "picture.removeBackground",
    "review.compare",
    "review.endCompare",
    "review.reject",
    "section.add",
    "section.move",
    "section.remove",
    "section.removeAll",
    "section.rename",
    "show.customShow",
    "show.setup",
    "slide.reuse",
    "smartArt.addNode",
    "smartArt.colors",
    "smartArt.demote",
    "smartArt.fromText",
    "smartArt.layout",
    "smartArt.picture",
    "smartArt.promote",
    "smartArt.removeNode",
    "smartArt.setNodes",
    "smartArt.style",
    "smartArt.toShapes",
    "smartArt.toText",
    "table.borders",
    "table.cellAlign",
    "table.cellFill",
    "table.cellMargins",
    "table.columnWidth",
    "table.deleteColumn",
    "table.deleteRow",
    "table.distributeColumns",
    "table.distributeRows",
    "table.drawLine",
    "table.eraseLine",
    "table.insertColumnLeft",
    "table.insertColumnRight",
    "table.insertRowAbove",
    "table.insertRowBelow",
    "table.merge",
    "table.options",
    "table.rowHeight",
    "table.split",
    "table.style",
    "transition.sound",
    "view.handoutMaster",
    "view.notesMaster",
    "view.slideMaster",
];

/// The step commands that add media (Ruling D14): their text while the room takes no steps.
/// Sorted; a subset of [`STEP`].
pub const MEDIA: &[&str] = &[
    "insert.audio",
    "insert.icon",
    "insert.photoAlbum",
    "insert.photoAlbumEdit",
    "insert.picture",
    "insert.video",
    "media.posterFrame",
    "picture.change",
    "smartArt.picture",
    "transition.sound",
];
