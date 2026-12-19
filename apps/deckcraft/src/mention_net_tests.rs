use super::*;

use deckcraft_engine::model::Mention;

const TOKEN: &str = "tok-123";

fn creds() -> Creds {
    Creds { server: "https://cloud.example".into(), token: TOKEN.into(), file_id: 42 }
}

fn note(n: usize) -> Note {
    let mentions = (0..n).map(|i| Mention::checked(MentionKind::User, &format!("u{i}"), &format!("User {i}")).expect("mention")).collect();
    Note { comment_id: "{C1}".into(), mentions, excerpt: "@User 0 look".into(), anchor: "c:{C1}".into() }
}

fn send(n: usize) -> MentionOut {
    MentionOut::Send { id: "mention-send-1".into(), note: note(n) }
}

/// A fake HTTP layer: every request (and the token it carried) is kept; each gets `answer`.
fn fake(answer: Result<(u16, &'static str), ()>) -> (Http, Arc<Mutex<Vec<(Request, String)>>>) {
    let seen: Arc<Mutex<Vec<(Request, String)>>> = Arc::default();
    let log = seen.clone();
    let http: Http = Arc::new(move |req: &Request, token: &str| {
        log.lock().unwrap().push((req.clone(), token.to_owned()));
        answer.map(|(s, b)| (s, b.to_owned()))
    });
    (http, seen)
}

fn session_json(server: &str, token: &str, expires: chrono::DateTime<chrono::Utc>) -> String {
    json!({"v": 1, "server": server, "fileId": 42, "ticket": "t", "relayUrl": "/craft", "room": "r",
        "assist": {"token": token, "expiresAt": expires.to_rfc3339(), "proof": true, "ai": false}})
    .to_string()
}

#[test]
fn the_session_file_gives_the_token_only_while_it_is_usable() {
    let now = chrono::Utc::now();
    let later = now + chrono::Duration::minutes(10);
    let c = creds_from(&session_json("https://cloud.example/", TOKEN, later), now).expect("usable");
    assert!(c.server == "https://cloud.example" && c.token == TOKEN && c.file_id == 42);
    assert!(creds_from(&session_json("https://cloud.example", TOKEN, now - chrono::Duration::seconds(1)), now).is_none(), "expired");
    assert!(creds_from(&session_json("http://cloud.example", TOKEN, later), now).is_none(), "plain http to another computer");
    assert!(creds_from(&session_json("http://127.0.0.1:8080", TOKEN, later), now).is_some(), "http on this computer");
    assert!(creds_from(&session_json("https://cloud.example", "bad token\n", later), now).is_none());
    let no_assist = json!({"v": 1, "server": "https://cloud.example", "fileId": 42, "ticket": "t"}).to_string();
    assert!(creds_from(&no_assist, now).is_none(), "an older launcher or server: no assist");
    let no_file = session_json("https://cloud.example", TOKEN, later).replace("\"fileId\":42,", "");
    assert!(creds_from(&no_file, now).is_none(), "no file to mention in");
}

#[test]
fn a_search_asks_the_token_route_for_the_sessions_file_with_the_token_in_the_header() {
    let (http, seen) = fake(Ok((200, r#"{"people":[{"kind":"user","id":"ada","label":"Ada","detail":"Nextcloud user","access":true}]}"#)));
    let out = MentionOut::Search { id: "mention-search-1".into(), q: "a d&a".into() };
    let answer = ask(&http, &creds(), &out);
    let Some((req, token)) = seen.lock().unwrap().first().cloned() else { panic!("no request") };
    assert_eq!(req.method, "GET");
    assert!(req.url.starts_with(&format!("https://cloud.example{SEARCH_PATH}?")), "{}", req.url);
    assert!(req.url.contains("fileId=42") && req.url.contains("q=a%20d%26a"), "{}", req.url);
    assert!(!req.url.contains(TOKEN), "never in the URL");
    assert_eq!(token, TOKEN);
    let MentionIn::Found { id, people } = answer.message else { panic!("not found") };
    assert_eq!(id, "mention-search-1");
    assert_eq!(people[0].mention.id, "ada");
}

#[test]
fn a_send_posts_the_pages_body_and_reads_who_needs_a_share() {
    let (http, seen) =
        fake(Ok((200, r#"{"sent":["u0"],"needShare":[{"kind":"user","id":"u1","label":"User 1"}],"skipped":[{"id":"u0","reason":"mail_failed"}]}"#)));
    let answer = ask(&http, &creds(), &send(2));
    let (req, _) = seen.lock().unwrap()[0].clone();
    assert_eq!(req.method, "POST");
    assert_eq!(req.url, format!("https://cloud.example{NOTIFY_PATH}"));
    let body: Value = serde_json::from_str(req.body.as_deref().unwrap_or("")).expect("json body");
    assert_eq!(body["fileId"], 42);
    assert_eq!(body["commentId"], "{C1}");
    assert_eq!(body["anchor"], "c:{C1}");
    assert_eq!(body["excerpt"], "@User 0 look");
    assert_eq!(body["mentions"][1], json!({"kind": "user", "id": "u1", "label": "User 1"}));
    let MentionIn::Sent { sent, need_share, skipped, .. } = answer.message else { panic!("not sent") };
    assert_eq!(sent, ["u0"]);
    assert_eq!(need_share[0].id, "u1");
    assert_eq!(skipped, vec![("u0".to_owned(), "mail_failed".to_owned())]);
}

#[test]
fn share_and_mention_goes_to_the_share_route_and_keeps_the_servers_reasons() {
    let (http, seen) = fake(Ok((200, r#"{"shared":[],"sent":[],"failed":[{"id":"u0","reason":"password_required"}]}"#)));
    let out = MentionOut::Share { id: "mention-share-1".into(), note: note(1) };
    let answer = ask(&http, &creds(), &out);
    assert_eq!(seen.lock().unwrap()[0].0.url, format!("https://cloud.example{SHARE_PATH}"));
    let MentionIn::Shared { failed, .. } = answer.message else { panic!("not shared") };
    assert_eq!(failed, vec![("u0".to_owned(), "password_required".to_owned())]);
}

#[test]
fn failures_read_as_the_page_reads_them() {
    for (status, code) in
        [(400, "bad_request"), (401, "signed_out"), (412, "signed_out"), (403, "forbidden"), (404, "not_found"), (429, "busy"), (500, "unavailable")]
    {
        let (http, _) = fake(Ok((status, "")));
        let answer = ask(&http, &creds(), &send(1));
        assert!(matches!(answer.message, MentionIn::SendFailed { ref error, .. } if error == code), "{status}");
        assert_eq!(answer.refused, status == 401, "only a 401 refuses the token");
    }
    let (http, _) = fake(Err(()));
    assert!(matches!(ask(&http, &creds(), &send(1)).message, MentionIn::SendFailed { ref error, .. } if error == "unavailable"));
    // A 200 the page would not read.
    let (http, _) = fake(Ok((200, r#"{"sent":["u0"]}"#)));
    assert!(matches!(ask(&http, &creds(), &send(1)).message, MentionIn::SendFailed { ref error, .. } if error == "unavailable"));
    let (http, _) = fake(Ok((500, "")));
    let search = MentionOut::Search { id: "mention-search-2".into(), q: "a".into() };
    assert!(matches!(ask(&http, &creds(), &search).message, MentionIn::SearchFailed { .. }));
}

#[test]
fn what_the_page_would_refuse_never_reaches_the_server() {
    let (http, seen) = fake(Ok((200, "{}")));
    let answer = ask(&http, &creds(), &send(MAX_MENTIONS + 1));
    assert!(matches!(answer.message, MentionIn::SendFailed { ref error, .. } if error == "bad_request"));
    let long = MentionOut::Search { id: "mention-search-3".into(), q: "x".repeat(MAX_Q + 1) };
    assert!(matches!(ask(&http, &creds(), &long).message, MentionIn::SearchFailed { .. }));
    assert!(seen.lock().unwrap().is_empty());
}

/// A session file of its own, and a host over a fake HTTP layer whose answers are collected.
struct Rig {
    dir: PathBuf,
    session: PathBuf,
    net: MentionNet,
    got: Arc<Mutex<Vec<MentionIn>>>,
}

fn rig(name: &str, http: Http) -> Rig {
    let dir = std::env::temp_dir().join(format!("deck-mentions-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let session = dir.join("s.json");
    let got: Arc<Mutex<Vec<MentionIn>>> = Arc::default();
    let sink = got.clone();
    let deliver: Deliver = Arc::new(move |m| sink.lock().unwrap().push(m));
    let net = MentionNet::new(&session, http, deliver);
    Rig { dir, session, net, got }
}

impl Rig {
    fn write(&self, token: &str) {
        std::fs::write(&self.session, session_json("https://cloud.example", token, chrono::Utc::now() + chrono::Duration::minutes(10))).unwrap();
    }

    fn take(&self) -> Vec<MentionIn> {
        std::mem::take(&mut *self.got.lock().unwrap())
    }

    /// Waits for the answer a request thread delivers.
    fn wait(&self) -> MentionIn {
        for _ in 0..500 {
            if let Some(m) = self.got.lock().unwrap().pop() {
                return m;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no answer");
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn host_says(got: &[MentionIn]) -> Option<bool> {
    got.iter().rev().find_map(|m| match m {
        MentionIn::Host { mentions, .. } => Some(*mentions),
        _ => None,
    })
}

#[test]
fn mentions_are_on_only_while_live_with_a_token() {
    let (http, _) = fake(Ok((200, "{}")));
    let mut r = rig("on", http);
    r.net.frame(true, Instant::now());
    assert_eq!(host_says(&r.take()), Some(false), "no token yet");
    r.write(TOKEN);
    r.net.read_soon();
    r.net.frame(true, Instant::now());
    assert_eq!(host_says(&r.take()), Some(true));
    r.net.frame(true, Instant::now());
    assert_eq!(host_says(&r.take()), None, "said once");
    r.net.frame(false, Instant::now());
    assert_eq!(host_says(&r.take()), Some(false), "the presentation left the room");
}

/// A desktop window has no page to reload: every failure its host can give reads without one.
#[test]
fn no_desktop_failure_tells_the_user_to_reload_a_page() {
    for status in [400, 401, 403, 404, 412, 429, 500, 503] {
        let text = deckcraft_ui_egui::mentions::error_text(error_code(status));
        assert!(!text.contains("page"), "{status}: {text}");
    }
    let signed_out = deckcraft_ui_egui::mentions::error_text(error_code(401));
    assert!(signed_out.contains("udinCraft Launcher"), "a refused token sends the user to the launcher: {signed_out}");
}

#[test]
fn the_host_answers_off_the_ui_thread_and_a_refused_token_turns_mentions_off_until_a_new_one() {
    let (http, seen) = fake(Ok((401, "")));
    let mut r = rig("refused", http);
    r.write(TOKEN);
    r.net.frame(true, Instant::now());
    r.take();
    let mut post = r.net.host();
    post(&send(1)).expect("handed to a request thread");
    assert!(matches!(r.wait(), MentionIn::SendFailed { ref error, .. } if error == "signed_out"));
    assert_eq!(seen.lock().unwrap().len(), 1);
    r.net.read_soon();
    r.net.frame(true, Instant::now());
    assert_eq!(host_says(&r.take()), Some(false), "the refused token is not used again");
    assert_eq!(post(&send(1)), Err("signed_out".to_owned()), "nothing is sent without a token");
    r.write("tok-456");
    r.net.read_soon();
    r.net.frame(true, Instant::now());
    assert_eq!(host_says(&r.take()), Some(true), "the launcher's renewed token turns it back on");
}
