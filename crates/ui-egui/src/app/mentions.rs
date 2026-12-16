//! The window's side of comment @mentions ([`crate::mentions`]): the page's answers each frame,
//! the searches and sends that fall due, posting a comment with its mentions, the comment field
//! with the picker, and the "can't open this file" questions.

use egui::{Key, Modifiers, Ui};
use serde_json::{Value, json};

use super::SlideApp;
use crate::mentions::{self, MentionOut};

impl SlideApp {
    /// Whether `@` opens the picker: a page that takes mentions frames the window.
    pub(crate) fn mentions_on(&self) -> bool {
        self.mentions.on() && self.services.host_mention.is_some()
    }

    fn post_mention(&mut self, out: &MentionOut) {
        let posted = match self.services.host_mention.as_mut() {
            Some(post) => post(out),
            None => Err("no page".to_owned()),
        };
        if let Err(e) = posted {
            log::warn!("mentions: a message did not reach the page: {e}");
            self.mentions.not_posted(out, &e);
        }
    }

    /// Before each frame: the page's answers, the search and the sends due, and a comment the page
    /// asked to open.
    pub(crate) fn pump_mentions(&mut self, ctx: &egui::Context) {
        for message in self.services.host_mentions.take() {
            self.mentions.answer(message);
        }
        self.open_asked_comment();
        let now = crate::monotonic_secs();
        if self.services.host_mention.is_some() {
            if let Some(out) = self.mentions.due_search(now) {
                self.post_mention(&out);
            }
            if let Some(due) = self.mentions.search_due_in(now) {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(due + 0.01));
            }
            let (session, live) = (&self.session, &self.live);
            // In the presentation, and (live) no step of this window still on its way: the room
            // took the comment.
            let committed = |doc: u64, id: &str| {
                let there = session.documents().iter().any(|d| d.uid == doc && deckcraft_model::find_comment(&d.doc.slides, id).is_some());
                let busy = live.as_ref().is_some_and(|l| l.live().doc() == doc && (l.live().step_waiting().is_some() || l.live().step_queued() > 0));
                there && !busy
            };
            let due = self.mentions.due_sends(&committed, now);
            for out in due {
                self.post_mention(&out);
            }
            if self.mentions.waiting() {
                ctx.request_repaint_after(std::time::Duration::from_millis(300));
            }
        }
        let notices = std::mem::take(&mut self.mentions.notices);
        for n in notices {
            self.notify(n.clone());
            self.set_status(n);
        }
    }

    /// `focusComment`: once the presentation that holds the comment is open, go to its slide and
    /// open it in the comments pane.
    fn open_asked_comment(&mut self) {
        let Some(id) = self.mentions.focus().map(str::to_owned) else { return };
        let Some((slide, thread, _)) = self.session.active().and_then(|d| deckcraft_model::find_comment(&d.doc.slides, &id)) else { return };
        self.mentions.focused();
        let _ = self.run("slide.go", json!({"index": slide}));
        self.ui.comment_focus = Some((slide, thread));
        self.ui.pane = Some("comments".into());
    }

    /// Post a comment (`comment.add`) or reply (`comment.reply`) typed in `field`, with the people
    /// chosen there that `text` still shows; their mention goes to the page once the comment is
    /// in. `false` when the command was refused.
    pub(crate) fn post_comment(&mut self, field: &str, command: &str, mut params: Value, text: &str) -> bool {
        let chosen = self.mentions.take_draft(field, text);
        let comment_id = deckcraft_engine::comment_id::new_comment_id();
        params["text"] = json!(text);
        params["commentId"] = json!(comment_id);
        if !chosen.is_empty() {
            params["mentions"] = serde_json::to_value(&chosen).unwrap_or(Value::Null);
        }
        let doc = self.session.active().map(|d| d.uid);
        if self.run(command, params).is_err() {
            return false;
        }
        if let Some(doc) = doc {
            self.mentions.posted(doc, &comment_id, text, chosen, crate::monotonic_secs());
        }
        true
    }
}

/// A comment field with the @mention picker: `field` names it (one draft per field). Without a
/// page that takes mentions it is the plain field.
pub(crate) fn mention_editor(
    app: &mut SlideApp,
    ui: &mut Ui,
    field: &str,
    text: &mut String,
    multiline: bool,
    hint: &str,
    width: f32,
) -> egui::Response {
    let id = egui::Id::unique(("mention-field", field));
    let active = app.mentions_on();
    let here = active && app.mentions.picker.as_ref().is_some_and(|p| p.field == field);
    let listed = here && app.mentions.picker.as_ref().is_some_and(|p| !p.people.is_empty());
    let focused = ui.memory(|m| m.has_focus(id));
    // The picker's keys, taken before the field sees them (Enter would post or break the line).
    let mut key = None;
    if here && focused {
        let keys: &[Key] = if listed { &[Key::ArrowDown, Key::ArrowUp, Key::Enter, Key::Tab, Key::Escape] } else { &[Key::Escape] };
        ui.input_mut(|i| key = keys.iter().copied().find(|k| i.consume_key(Modifiers::NONE, *k)));
    }
    let edit = if multiline { egui::TextEdit::multiline(text).desired_rows(4) } else { egui::TextEdit::singleline(text) };
    let out = edit.id(id).hint_text(hint).desired_width(width).show(ui);
    let mut response = out.response.response.clone();
    if !active {
        return response;
    }
    let now = crate::monotonic_secs();
    let mut caret_to = None;
    match key {
        Some(Key::ArrowDown) => app.mentions.step(1),
        Some(Key::ArrowUp) => app.mentions.step(-1),
        Some(Key::Escape) => app.mentions.dismiss(),
        Some(Key::Enter | Key::Tab) => caret_to = app.mentions.choose(None, text),
        _ => {}
    }
    if caret_to.is_none() {
        if response.has_focus() {
            let caret = out.cursor_range.map_or(text.chars().count(), |c| c.primary.index.0);
            let q = mentions::active_query(text, caret, &app.mentions.chosen(field));
            app.mentions.typed(field, q, now);
        } else if here {
            // Focus left the field: the picker closes, unless the press is on its list.
            let on_list =
                app.mentions.picker.as_ref().and_then(|p| p.popup).is_some_and(|r| ui.ctx().pointer_latest_pos().is_some_and(|pos| r.contains(pos)));
            if !on_list {
                app.mentions.typed(field, None, now);
            }
        }
    }
    let listing = app.mentions.picker.as_ref().filter(|p| p.field == field && !p.people.is_empty()).map(|p| (p.people.clone(), p.selected));
    if let Some((rows, selected)) = listing {
        let t = crate::theme::Tokens::get(ui.ctx());
        let shown = egui::Area::new(id.with("people")).order(egui::Order::Foreground).fixed_pos(response.rect.left_bottom()).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(egui::RichText::new(crate::live::tr(mentions::PEOPLE_TEXT)).size(11.0).color(t.text_dim));
                let mut clicked = None;
                for (i, p) in rows.iter().enumerate() {
                    let mut line = format!("{} · {}", p.mention.label, p.detail);
                    if !p.access {
                        line = format!("{line} · {}", crate::live::tr(mentions::NO_ACCESS_YET_TEXT));
                    }
                    if ui.selectable_label(i == selected, line).clicked() {
                        clicked = Some(i);
                    }
                }
                clicked
            })
        });
        if let Some(p) = app.mentions.picker.as_mut() {
            p.popup = Some(shown.response.rect);
        }
        if let Some(i) = shown.inner.inner {
            caret_to = app.mentions.choose(Some(i), text);
        }
    }
    if let Some(caret) = caret_to {
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(caret))));
            state.store(ui.ctx(), id);
        }
        ui.memory_mut(|m| m.request_focus(id));
        response.mark_changed();
    }
    if let Some(due) = app.mentions.search_due_in(now) {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(due + 0.01));
    }
    response
}

/// The "<name> can't open this file" questions, at the top of the comments pane.
pub(crate) fn share_prompts(app: &mut SlideApp, ui: &mut Ui) {
    if app.mentions.prompts.is_empty() {
        return;
    }
    let t = crate::theme::Tokens::get(ui.ctx());
    let mut act: Option<(usize, bool)> = None;
    for (i, p) in app.mentions.prompts.iter().enumerate() {
        egui::Frame::NONE.fill(t.chrome).corner_radius(egui::CornerRadius::same(6)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(crate::live::tr(mentions::CANT_OPEN_TEXT).replace("{name}", p.person()));
            ui.horizontal(|ui| {
                if ui.button(crate::live::tr(mentions::SHARE_AND_MENTION_TEXT)).clicked() {
                    act = Some((i, true));
                }
                if ui.button(crate::live::tr(mentions::CANCEL_TEXT)).clicked() {
                    act = Some((i, false));
                }
            });
        });
        ui.add_space(4.0);
    }
    match act {
        Some((i, true)) => {
            if let Some(out) = app.mentions.share(i) {
                app.post_mention(&out);
            }
        }
        Some((i, false)) => app.mentions.cancel(i),
        None => {}
    }
    ui.separator();
}
