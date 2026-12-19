use deckcraft_model::{Mention, MentionKind};

use super::*;

const C1: &str = "{3F2504E0-4F89-41D3-9A0C-0305E82C3301}";

fn person(id: &str, label: &str, access: bool) -> Person {
    Person { mention: Mention::checked(MentionKind::User, id, label).expect("mention"), detail: "Nextcloud user".into(), access }
}

fn on() -> Mentions {
    let mut m = Mentions::default();
    m.answer(MentionIn::Host { mentions: true, focus: None });
    m
}

/// Type `text` with the caret at its end into `field`, as the editor does each frame.
fn typed(m: &mut Mentions, field: &str, text: &str, now: f64) {
    let q = active_query(text, text.chars().count(), &m.chosen(field));
    m.typed(field, q, now);
}

/// The search the picker posts once typing pauses, answered with `people`.
fn search_and_answer(m: &mut Mentions, now: f64, people: Vec<Person>) -> String {
    let Some(MentionOut::Search { id, q }) = m.due_search(now) else { panic!("a search is due") };
    m.answer(MentionIn::Found { id, people });
    q
}

#[test]
fn the_query_is_the_text_after_an_at_at_a_word_start() {
    assert_eq!(active_query("Hi @ad", 6, &[]), Some((3, "ad".into())));
    assert_eq!(active_query("@", 1, &[]), Some((0, String::new())), "a bare @ lists people");
    assert_eq!(active_query("Hi @Ada Lo", 10, &[]), Some((3, "Ada Lo".into())), "a name with a space");
    assert_eq!(active_query("mail a@b", 8, &[]), None, "an @ inside a word is an address");
    assert_eq!(active_query("@ada\nnext", 9, &[]), None, "another line");
    assert_eq!(active_query("@ada ", 5, &[]), None, "a space after the name ends it");
    assert_eq!(active_query("Hi @ad and more", 6, &[]), Some((3, "ad".into())), "the caret decides, not the end");
    let long = format!("@{}", "a".repeat(MAX_QUERY_CHARS + 1));
    assert_eq!(active_query(&long, long.chars().count(), &[]), None, "too long");
    assert_eq!(active_query("@Ada Lovelace p", 15, &["Ada Lovelace".into()]), None, "a chosen person is not searched again");
}

/// An address typed after `@` stays one query to its end, so the page can offer the address
/// (it does only for a whole address); a plain address in the text still opens nothing.
#[test]
fn an_address_after_an_at_is_one_query() {
    let text = "Hi @sweeping.speed@gmail.com";
    assert_eq!(active_query(text, text.chars().count(), &[]), Some((3, "sweeping.speed@gmail.com".into())));
    assert_eq!(active_query("@bob@", 5, &[]), Some((0, "bob@".into())), "the list stays open while the domain is typed");
    assert_eq!(active_query("mail bob@x.org", 14, &[]), None, "an address without a leading @");
    assert_eq!(active_query("@bob@x@y", 8, &[]), None, "two more @ is no address");
    assert_eq!(active_query("@bob@x y", 8, &[]), None, "an address has no space");
    assert_eq!(active_query("@@x", 3, &[]), None);
}

#[test]
fn the_picker_asks_the_page_once_typing_pauses_and_keeps_only_the_newest_answer() {
    let mut m = on();
    typed(&mut m, "new", "@a", 0.0);
    assert!(m.due_search(0.1).is_none(), "debounced");
    let Some(MentionOut::Search { id: first, q }) = m.due_search(0.3) else { panic!("due") };
    assert_eq!(q, "a");
    assert!(m.due_search(0.4).is_none(), "the same query is not asked twice");
    typed(&mut m, "new", "@ad", 0.5);
    let Some(MentionOut::Search { id: second, q }) = m.due_search(0.8) else { panic!("due") };
    assert_eq!(q, "ad");
    m.answer(MentionIn::Found { id: first, people: vec![person("old", "Old", true)] });
    assert!(m.picker.as_ref().is_some_and(|p| p.people.is_empty()), "a stale answer is dropped");
    let many: Vec<Person> = (0..20).map(|i| person(&format!("u{i}"), &format!("U{i}"), true)).collect();
    m.answer(MentionIn::Found { id: second, people: many });
    assert!(m.picker.as_ref().is_some_and(|p| !p.people.is_empty() && p.people.len() <= MAX_PEOPLE));
}

#[test]
fn without_mentions_from_the_page_there_is_no_picker() {
    let mut m = Mentions::default();
    typed(&mut m, "new", "@a", 0.0);
    assert!(m.picker.is_none() && m.due_search(1.0).is_none());
    let mut m = on();
    typed(&mut m, "new", "@a", 0.0);
    m.answer(MentionIn::Host { mentions: false, focus: None });
    assert!(m.picker.is_none(), "a page that stops taking mentions closes it");
}

#[test]
fn keys_move_choose_and_close_the_picker() {
    let mut m = on();
    let mut text = String::from("Hi @a");
    typed(&mut m, "new", &text, 0.0);
    search_and_answer(&mut m, 1.0, vec![person("ada", "Ada Lovelace", true), person("al", "Al", false)]);
    m.step(1);
    m.step(1);
    m.step(-1);
    assert_eq!(m.picker.as_ref().map(|p| p.selected), Some(1), "down, down wraps, up");
    let caret = m.choose(None, &mut text).expect("chosen");
    assert_eq!(text, "Hi @Al ");
    assert_eq!(caret, text.chars().count(), "the caret is after the name");
    assert!(m.picker.is_none());
    // Escape closes it for that @ only.
    text.push_str("@b");
    typed(&mut m, "new", &text, 2.0);
    assert!(m.picker.is_some());
    m.dismiss();
    typed(&mut m, "new", &format!("{text}o"), 2.1);
    assert!(m.picker.is_none(), "stays closed for the same @");
    typed(&mut m, "new", "Hi @Al @bo @c", 2.2);
    assert!(m.picker.is_some(), "a new @ opens it again");
}

#[test]
fn the_posted_comment_mentions_only_people_its_text_still_shows() {
    let mut m = on();
    let mut text = String::from("@a");
    typed(&mut m, "new", &text, 0.0);
    search_and_answer(&mut m, 1.0, vec![person("ada", "Ada", true)]);
    m.choose(Some(0), &mut text);
    text.push_str("and @b");
    typed(&mut m, "new", &text, 2.0);
    search_and_answer(&mut m, 3.0, vec![person("bob", "Bob", true)]);
    m.choose(Some(0), &mut text);
    // The person typed the second name away again.
    let text = text.replace("@Bob ", "");
    let kept = m.take_draft("new", &text);
    assert_eq!(kept.iter().map(|k| k.id.as_str()).collect::<Vec<_>>(), ["ada"]);
    assert!(m.take_draft("new", &text).is_empty(), "the field's choices are cleared");
}

#[test]
fn a_mention_is_sent_once_after_the_comment_is_committed() {
    let mut m = on();
    let ada = person("ada", "Ada", true).mention;
    m.posted(7, C1, "@Ada look", vec![ada.clone()], 0.0);
    let committed = std::cell::Cell::new(false);
    let check = |doc: u64, id: &str| doc == 7 && id == C1 && committed.get();
    assert!(m.due_sends(&check, 1.0).is_empty(), "not before the room took the comment");
    committed.set(true);
    let sent = m.due_sends(&check, 2.0);
    let [MentionOut::Send { note, .. }] = sent.as_slice() else { panic!("one send: {sent:?}") };
    assert_eq!(note.comment_id, C1);
    assert_eq!(note.anchor, anchor(C1));
    assert_eq!(note.mentions, vec![ada.clone()]);
    assert!(m.due_sends(&check, 3.0).is_empty(), "sent once");
    // The same comment posted again with a new person sends only the new one.
    let bob = person("bob", "Bob", true).mention;
    m.posted(7, C1, "@Ada @Bob", vec![ada, bob.clone()], 4.0);
    let sent = m.due_sends(&check, 5.0);
    let [MentionOut::Send { note, .. }] = sent.as_slice() else { panic!("one send: {sent:?}") };
    assert_eq!(note.mentions, vec![bob]);
}

#[test]
fn a_person_without_access_is_asked_about_and_shared_only_on_the_click() {
    let mut m = on();
    let (ada, bob) = (person("ada", "Ada", true).mention, person("bob", "Bob", false).mention);
    m.posted(1, C1, "@Ada @Bob", vec![ada, bob.clone()], 0.0);
    let sent = m.due_sends(&|_, _| true, 1.0);
    let Some(MentionOut::Send { id, .. }) = sent.first() else { panic!("sent") };
    m.answer(MentionIn::Sent { id: id.clone(), sent: vec![], need_share: vec![bob.clone()], skipped: vec![] });
    assert_eq!(m.prompts.len(), 1);
    assert_eq!(m.prompts[0].person(), "Bob");
    let Some(MentionOut::Share { id, note }) = m.share(0) else { panic!("share") };
    assert_eq!(note.mentions, vec![bob.clone()]);
    assert!(m.prompts.is_empty());
    m.answer(MentionIn::Shared { id, shared: vec!["bob".into()], sent: vec!["bob".into()], failed: vec![] });
    assert!(m.notices.iter().any(|n| n.contains("Bob")), "{:?}", m.notices);
    // Cancel keeps the comment and tells nobody.
    m.posted(1, "{9A1C2B3D-1111-4222-8333-444455556666}", "@Bob", vec![bob.clone()], 2.0);
    let sent = m.due_sends(&|_, _| true, 3.0);
    let Some(MentionOut::Send { id, .. }) = sent.first() else { panic!("sent") };
    m.answer(MentionIn::Sent { id: id.clone(), sent: vec![], need_share: vec![bob], skipped: vec![] });
    m.cancel(0);
    assert!(m.prompts.is_empty() && m.share(0).is_none());
}

#[test]
fn a_failed_send_can_go_out_again() {
    let mut m = on();
    let ada = person("ada", "Ada", true).mention;
    m.posted(1, C1, "@Ada", vec![ada.clone()], 0.0);
    let sent = m.due_sends(&|_, _| true, 1.0);
    let Some(out) = sent.first() else { panic!("sent") };
    m.not_posted(out, "no page");
    assert_eq!(m.notices.len(), 1, "the person is told it did not go out: {:?}", m.notices);
    m.posted(1, C1, "@Ada", vec![ada], 2.0);
    assert_eq!(m.due_sends(&|_, _| true, 3.0).len(), 1);
}

/// The desktop host refuses a send it has no token for with `signed_out`: the line names the
/// launcher, while the web app's `session_expired` keeps its page wording.
#[test]
fn a_send_refused_for_signing_out_on_the_desktop_names_the_launcher() {
    let mut m = on();
    m.posted(1, C1, "@Ada", vec![person("ada", "Ada", true).mention], 0.0);
    let sent = m.due_sends(&|_, _| true, 1.0);
    let Some(out) = sent.first() else { panic!("sent") };
    m.not_posted(out, "signed_out");
    let line = m.notices.first().cloned().unwrap_or_default();
    assert!(line.contains("udinCraft Launcher") && !line.contains("page"), "{:?}", m.notices);
    assert!(error_text("session_expired").contains("reload the page"), "the web app's wording stays");
}

#[test]
fn the_page_can_ask_to_open_a_comment_once_per_value() {
    let mut m = Mentions::default();
    m.answer(MentionIn::Host { mentions: false, focus: Some(format!("c:{C1}")) });
    assert_eq!(m.focus(), Some(C1));
    m.focused();
    assert_eq!(m.focus(), None);
    // The same value again (a restored page, the closing `host` message) does not move the window.
    m.answer(MentionIn::Host { mentions: true, focus: Some(format!("c:{C1}")) });
    assert_eq!(m.focus(), None);
    m.answer(MentionIn::Host { mentions: true, focus: Some("c:{9A1C2B3D-1111-4222-8333-444455556666}".into()) });
    assert!(m.focus().is_some(), "another comment does");
}

/// The page's codes read as plain sentences; a person the server skipped for a reason worth
/// telling is named, the others (self, already sent) are not.
#[test]
fn failures_and_skips_read_as_sentences() {
    let mut m = on();
    let (ada, bob) = (person("ada", "Ada", true).mention, person("bob", "Bob", true).mention);
    m.posted(1, C1, "@Ada @Bob", vec![ada, bob], 0.0);
    let sent = m.due_sends(&|_, _| true, 1.0);
    let Some(MentionOut::Send { id, .. }) = sent.first() else { panic!("sent") };
    let skipped = vec![("ada".to_owned(), "mail_failed".to_owned()), ("bob".to_owned(), "already_sent".to_owned())];
    m.answer(MentionIn::Sent { id: id.clone(), sent: vec![], need_share: vec![], skipped });
    assert_eq!(m.notices.len(), 1, "{:?}", m.notices);
    assert!(m.notices[0].contains("Ada") && !m.notices[0].contains("mail_failed"), "{:?}", m.notices);
    for code in ["busy", "no_share_permission", "something new"] {
        assert!(!error_text(code).contains('_') && !error_text(code).is_empty(), "{code}");
    }
}

#[test]
fn an_excerpt_is_cut_at_a_word() {
    let long = "word ".repeat(200);
    let e = excerpt(&long);
    assert!(e.chars().count() <= MAX_EXCERPT_CHARS && e.ends_with('…') && !e.contains("wor…"), "{e}");
    assert_eq!(excerpt(" short "), "short");
}

/// More people than one message takes go out in several sends of at most ten, each person once.
#[test]
fn many_mentions_go_out_in_sends_of_at_most_ten() {
    for n in [11, 20] {
        let mut m = on();
        let people: Vec<Mention> = (0..n).map(|i| person(&format!("u{i}"), &format!("U{i}"), true).mention).collect();
        m.posted(1, C1, "text", people, 0.0);
        let sent = m.due_sends(&|_, _| true, 1.0);
        let sizes: Vec<usize> = sent
            .iter()
            .map(|o| match o {
                MentionOut::Send { note, .. } => note.mentions.len(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert!(sizes.len() > 1 && sizes.iter().all(|s| *s <= MAX_PER_SEND), "{n}: {sizes:?}");
        assert_eq!(sizes.iter().sum::<usize>(), n, "everyone once");
    }
}

/// The server's final codes (craft_office MN1 review fixes) read as sentences that name the
/// person: a user told in Nextcloud whose email failed is not a failed mention, a person told
/// too often today is named, and so is a share that needs a password.
#[test]
fn the_final_server_codes_name_the_person() {
    let mut m = on();
    let (ada, bob, cy) = (person("ada", "Ada", true).mention, person("bob", "Bob", true).mention, person("cy", "Cy", true).mention);
    m.posted(1, C1, "@Ada @Bob @Cy", vec![ada.clone(), bob, cy], 0.0);
    let sent = m.due_sends(&|_, _| true, 1.0);
    let Some(MentionOut::Send { id, .. }) = sent.first() else { panic!("sent") };
    let skipped = vec![("ada".to_owned(), "mail_failed".to_owned()), ("bob".to_owned(), "rate_limited".to_owned())];
    m.answer(MentionIn::Sent { id: id.clone(), sent: vec!["ada".into(), "cy".into()], need_share: vec![], skipped });
    let ada_line = m.notices.iter().find(|n| n.contains("Ada")).cloned().unwrap_or_default();
    assert!(ada_line.contains("email") && !ada_line.contains("not told"), "told in Nextcloud, only not emailed: {:?}", m.notices);
    let bob_line = m.notices.iter().find(|n| n.contains("Bob")).cloned().unwrap_or_default();
    assert!(!bob_line.is_empty() && !bob_line.contains("rate_limited"), "rate_limited names the person: {:?}", m.notices);
    assert!(!m.notices.iter().any(|n| n.contains("Cy")), "a person told fully is not mentioned");
    // A share that needs a password, and a person shared with but told too often today.
    m.notices.clear();
    m.posted(1, "{9A1C2B3D-1111-4222-8333-444455556666}", "@Ada @Bob", vec![ada.clone(), person("bob", "Bob", false).mention], 2.0);
    let sent = m.due_sends(&|_, _| true, 3.0);
    let Some(MentionOut::Send { id, .. }) = sent.first() else { panic!("sent") };
    m.answer(MentionIn::Sent { id: id.clone(), sent: vec![], need_share: vec![ada, person("bob", "Bob", false).mention], skipped: vec![] });
    let Some(MentionOut::Share { id: a, .. }) = m.share(0) else { panic!("share") };
    let Some(MentionOut::Share { id: b, .. }) = m.share(0) else { panic!("share") };
    m.answer(MentionIn::Shared { id: a, shared: vec![], sent: vec![], failed: vec![("ada".into(), "password_required".into())] });
    m.answer(MentionIn::Shared { id: b, shared: vec!["bob".into()], sent: vec![], failed: vec![("bob".into(), "rate_limited".into())] });
    let ada_line = m.notices.iter().find(|n| n.contains("Ada")).cloned().unwrap_or_default();
    assert!(ada_line.contains("password"), "{:?}", m.notices);
    let bob_line = m.notices.iter().find(|n| n.contains("Bob")).cloned().unwrap_or_default();
    assert!(bob_line.starts_with("Shared with Bob") && !bob_line.contains("rate_limited"), "shared, not told: {:?}", m.notices);
    assert!(error_text("session_expired").contains("reload"), "{}", error_text("session_expired"));
}
