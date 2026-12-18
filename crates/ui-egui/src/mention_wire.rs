//! The `deckcraft:` mention messages as JSON (craft_office's MN1 contract): what the page sends is
//! checked field by field, and what the app sends is built as the page reads it. Pure, so it runs
//! natively. The web shell (`deckcraft-web`'s `mentions`) posts them to the framing page; the
//! desktop app (`apps/deckcraft`'s `mention_net`) reads its HTTP answers through [`parse`] too, so
//! both read the server's answers the same way.

use crate::mentions::{MAX_PEOPLE, MAX_QUERY_CHARS, MentionIn, MentionOut, Note, Person};
use deckcraft_model::{Mention, MentionKind};
use serde_json::{Value, json};

/// The longest `focusComment` anchor taken.
const MAX_ANCHOR: usize = 512;
/// The longest error or reason kept from the page.
const MAX_ERROR_CHARS: usize = 200;

/// Whether `kind` (a message's `type`) is one the app reads; the listener checks it before it
/// serialises anything.
pub fn wants(kind: &str) -> bool {
    matches!(
        kind.strip_prefix("deckcraft:"),
        Some(
            "host"
                | "mention-search-result"
                | "mention-search-failed"
                | "mention-send-result"
                | "mention-send-failed"
                | "mention-share-result"
                | "mention-share-failed"
        )
    )
}

/// One message from the page, or `None` when it is not a usable mention message.
pub fn parse(json: &str) -> Option<MentionIn> {
    let v: Value = serde_json::from_str(json).ok()?;
    let kind = v.get("type")?.as_str()?.strip_prefix("deckcraft:")?;
    match kind {
        // `mentions` only for a JSON `true`; a guest's page leaves it out.
        "host" => Some(MentionIn::Host {
            mentions: v.get("mentions").and_then(Value::as_bool) == Some(true),
            focus: v
                .get("focusComment")
                .and_then(Value::as_str)
                .filter(|a| !a.is_empty() && a.len() <= MAX_ANCHOR && !a.chars().any(char::is_control))
                .map(str::to_owned),
        }),
        "mention-search-result" => {
            let people = v.get("people")?.as_array()?.iter().filter_map(person).take(MAX_PEOPLE).collect();
            Some(MentionIn::Found { id: id(&v)?, people })
        }
        "mention-search-failed" => Some(MentionIn::SearchFailed { id: id(&v)? }),
        "mention-send-result" => Some(MentionIn::Sent {
            id: id(&v)?,
            sent: strings(&v, "sent"),
            need_share: list(&v, "needShare").iter().filter_map(mention).collect(),
            skipped: reasons(&v, "skipped"),
        }),
        "mention-send-failed" => Some(MentionIn::SendFailed { id: id(&v)?, error: error(&v) }),
        "mention-share-result" => {
            Some(MentionIn::Shared { id: id(&v)?, shared: strings(&v, "shared"), sent: strings(&v, "sent"), failed: reasons(&v, "failed") })
        }
        "mention-share-failed" => Some(MentionIn::ShareFailed { id: id(&v)?, error: error(&v) }),
        _ => None,
    }
}

/// A message to the page as JSON.
pub fn build(out: &MentionOut) -> String {
    match out {
        MentionOut::Search { id, q } => {
            let q: String = q.chars().take(MAX_QUERY_CHARS).collect();
            json!({"type": "deckcraft:mention-search", "id": id, "q": q})
        }
        MentionOut::Send { id, note } => note_json("deckcraft:mention-send", id, note),
        MentionOut::Share { id, note } => note_json("deckcraft:mention-share", id, note),
    }
    .to_string()
}

fn note_json(kind: &str, id: &str, note: &Note) -> Value {
    let mentions: Vec<Value> = note.mentions.iter().map(mention_json).collect();
    json!({"type": kind, "id": id, "commentId": note.comment_id, "mentions": mentions, "excerpt": note.excerpt, "anchor": note.anchor})
}

fn mention_json(m: &Mention) -> Value {
    let kind = match m.kind {
        MentionKind::User => "user",
        MentionKind::Email => "email",
    };
    json!({"kind": kind, "id": m.id, "label": m.label})
}

fn id(v: &Value) -> Option<String> {
    let id = v.get("id")?.as_str()?;
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).then(|| id.to_string())
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// A list of ids (`sent`, `shared`); anything that is not a string is left out.
fn strings(v: &Value, key: &str) -> Vec<String> {
    list(v, key).iter().filter_map(|s| s.as_str().map(str::to_owned)).collect()
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(MAX_ERROR_CHARS).collect()
}

fn error(v: &Value) -> String {
    v.get("error").and_then(Value::as_str).map(clean).filter(|e| !e.is_empty()).unwrap_or_else(|| "unavailable".to_owned())
}

/// `[{id, reason}]`.
fn reasons(v: &Value, key: &str) -> Vec<(String, String)> {
    list(v, key)
        .iter()
        .filter_map(|r| Some((r.get("id")?.as_str()?.to_owned(), clean(r.get("reason").and_then(Value::as_str).unwrap_or("")))))
        .collect()
}

fn mention(v: &Value) -> Option<Mention> {
    let kind = match v.get("kind")?.as_str()? {
        "user" => MentionKind::User,
        "email" => MentionKind::Email,
        _ => return None,
    };
    Mention::checked(kind, v.get("id")?.as_str()?, v.get("label")?.as_str()?)
}

fn person(v: &Value) -> Option<Person> {
    Some(Person {
        mention: mention(v)?,
        detail: v.get("detail").and_then(Value::as_str).map(clean).unwrap_or_default(),
        // `null` (the caller may not share the file) or missing is unknown: no "can't open" hint; the server's
        // `needShare` decides.
        access: v.get("access").and_then(Value::as_bool).unwrap_or(true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The listener serialises only these: never `deckcraft:open`, which carries a whole file.
    #[test]
    fn only_mention_answers_and_host_are_read() {
        assert!(wants("deckcraft:host") && wants("deckcraft:mention-send-result"));
        assert!(!wants("deckcraft:open") && !wants("deckcraft:mention-send") && !wants("wordcraft:host"));
    }

    #[test]
    fn host_says_mentions_only_for_true_and_passes_the_comment_to_open() {
        let on = parse(r#"{"type":"deckcraft:host","saves":true,"mentions":true,"focusComment":"c:{A}"}"#);
        assert_eq!(on, Some(MentionIn::Host { mentions: true, focus: Some("c:{A}".into()) }));
        let guest = parse(r#"{"type":"deckcraft:host","saves":true,"mentions":"true"}"#);
        assert_eq!(guest, Some(MentionIn::Host { mentions: false, focus: None }));
        assert_eq!(parse(r#"{"type":"wordcraft:host","mentions":true}"#), None, "another app's");
    }

    #[test]
    fn search_results_keep_good_rows_only() {
        let m = parse(
            r#"{"type":"deckcraft:mention-search-result","id":"mention-search-1","people":[
                {"kind":"user","id":"ada","label":"Ada","detail":"Nextcloud user","access":true},
                {"kind":"email","id":"Bob@Example.org","label":"bob@example.org","detail":"bob@example.org","access":false},
                {"kind":"group","id":"g","label":"G"},
                {"kind":"user","id":"","label":"Nobody"}]}"#,
        );
        let Some(MentionIn::Found { id, people }) = m else { panic!("{m:?}") };
        assert_eq!(id, "mention-search-1");
        assert_eq!(people.len(), 2);
        assert!(people[0].access && !people[1].access);
        assert_eq!(people[1].mention.id, "bob@example.org");
        assert_eq!(parse(r#"{"type":"deckcraft:mention-search-result","id":"bad id","people":[]}"#), None);
    }

    #[test]
    fn access_unknown_to_the_caller_shows_no_hint() {
        // The page says null when the caller may not share the file: nobody knows, so no "can't open" hint.
        let m = parse(
            r#"{"type":"deckcraft:mention-search-result","id":"mention-search-9","people":[
                {"kind":"user","id":"ada","label":"Ada","detail":"Nextcloud user","access":null},
                {"kind":"user","id":"cy","label":"Cy","detail":"Nextcloud user"},
                {"kind":"user","id":"bo","label":"Bo","detail":"Nextcloud user","access":false}]}"#,
        );
        let Some(MentionIn::Found { people, .. }) = m else { panic!("{m:?}") };
        assert!(people[0].access, "null: unknown, no hint");
        assert!(people[1].access, "missing: unknown, no hint");
        assert!(!people[2].access, "false: known, the hint shows");
    }

    #[test]
    fn send_and_share_answers_read_their_lists() {
        let sent = parse(
            r#"{"type":"deckcraft:mention-send-result","id":"mention-send-2","sent":["ada"],
                "needShare":[{"kind":"email","id":"bob@example.org","label":"Bob"}],"skipped":[{"id":"cy","reason":"mail_failed"}]}"#,
        );
        let Some(MentionIn::Sent { sent, need_share, skipped, .. }) = sent else { panic!("{sent:?}") };
        assert_eq!(sent, ["ada"], "who was told travels too");
        assert_eq!(need_share[0].id, "bob@example.org");
        assert_eq!(skipped, vec![("cy".to_owned(), "mail_failed".to_owned())]);
        let shared = parse(r#"{"type":"deckcraft:mention-share-result","id":"mention-share-3","shared":["bob@example.org"],"sent":[],"failed":[]}"#);
        assert!(matches!(shared, Some(MentionIn::Shared { ref shared, .. }) if shared == &["bob@example.org"]));
        let failed = parse(r#"{"type":"deckcraft:mention-share-failed","id":"mention-share-4"}"#);
        assert!(matches!(failed, Some(MentionIn::ShareFailed { ref error, .. }) if error == "unavailable"));
    }

    #[test]
    fn sends_are_built_as_the_page_reads_them() {
        let note = Note {
            comment_id: "{3F2504E0-4F89-41D3-9A0C-0305E82C3301}".into(),
            mentions: vec![Mention::checked(MentionKind::User, "ada", "Ada").expect("m")],
            excerpt: "@Ada look".into(),
            anchor: "c:{3F2504E0-4F89-41D3-9A0C-0305E82C3301}".into(),
        };
        let v: Value = serde_json::from_str(&build(&MentionOut::Send { id: "mention-send-1".into(), note: note.clone() })).expect("json");
        assert_eq!(v["type"], "deckcraft:mention-send");
        assert_eq!(v["commentId"], note.comment_id.as_str());
        assert_eq!(v["mentions"], json!([{"kind": "user", "id": "ada", "label": "Ada"}]));
        assert_eq!(v["anchor"], note.anchor.as_str());
        let v: Value = serde_json::from_str(&build(&MentionOut::Share { id: "mention-share-1".into(), note })).expect("json");
        assert_eq!(v["type"], "deckcraft:mention-share");
        let v: Value = serde_json::from_str(&build(&MentionOut::Search { id: "mention-search-1".into(), q: "a".repeat(100) })).expect("json");
        assert!(v["q"].as_str().is_some_and(|q| q.chars().count() <= MAX_QUERY_CHARS));
    }
}
