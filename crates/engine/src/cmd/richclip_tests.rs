use super::*;

#[test]
fn style_on_other_tags_ends_at_their_close() {
    type Prop = fn(&RunProps) -> bool;
    let cases: [(&str, &str, Prop); 3] = [
        ("span", "font-weight:bold", |p| p.bold == Some(true)),
        ("span", "font-style:italic", |p| p.italic == Some(true)),
        ("mark", "text-decoration:underline", |p| p.underline.is_some()),
    ];
    for (tag, style, prop) in cases {
        let body = html_to_body(&format!("<p><{tag} style=\"{style}\">link</{tag}> plain</p>")).unwrap();
        let runs = &body.paragraphs[0].runs;
        let first = runs.iter().find(|r| r.text.contains("link")).unwrap();
        let last = runs.iter().find(|r| r.text.contains("plain")).unwrap();
        assert!(prop(&first.props), "{tag}: {runs:?}");
        assert!(last.props.bold.is_none() && last.props.italic.is_none() && last.props.underline.is_none(), "{tag}: {runs:?}");
    }
}

#[test]
fn text_before_an_opening_block_tag_is_its_own_paragraph() {
    for tag in ["div", "p", "h1"] {
        let body = html_to_body(&format!("Hello<{tag}>world</{tag}>")).unwrap();
        let texts: Vec<String> = body.paragraphs.iter().map(|p| p.runs.iter().map(|r| r.text.as_str()).collect()).collect();
        assert_eq!(texts, ["Hello", "world"], "{tag}");
    }
}

#[test]
fn google_docs_normal_weight_wrapper_is_not_bold() {
    let html =
        "<meta charset=\"utf-8\"><b style=\"font-weight:normal;\" id=\"docs-internal-guid-1\"><span style=\"font-weight:400\">plain words</span></b>";
    let body = html_to_body(html).unwrap();
    assert_eq!(body.text(), "plain words");
    assert_ne!(body.paragraphs[0].runs[0].props.bold, Some(true));
    assert_eq!(html_to_body("<b>strong</b>").unwrap().paragraphs[0].runs[0].props.bold, Some(true));
    assert_eq!(html_to_body("<span style=\"font-weight:700\">heavy</span>").unwrap().paragraphs[0].runs[0].props.bold, Some(true));
}

#[test]
fn entities_and_bare_ampersands_read_as_typed() {
    let text = |html: &str| html_to_body(html).unwrap().text();
    assert_eq!(text("<p>R&D costs; up</p>"), "R&D costs; up");
    assert_eq!(text("<p>A &amp; B &#38; C &#x26; D</p>"), "A & B & C & D");
    let hostile = format!("<p>{}</p>", "&".repeat(2000));
    assert_eq!(text(&hostile), "&".repeat(2000));
}

#[test]
fn a_newline_in_html_text_is_a_space_and_br_a_line_break() {
    let body = html_to_body("<p>Hello\r\n  world</p>").unwrap();
    assert_eq!(body.text(), "Hello world");
    let body = html_to_body("<p>one<br>two</p>").unwrap();
    assert_eq!(body.paragraphs.len(), 1, "{body:?}");
    assert!(body.paragraphs[0].runs.iter().any(|r| matches!(r.kind, RunKind::Break)));
}

#[test]
fn every_run_property_round_trips_through_the_html() {
    let mut red = RunProps {
        bold: Some(true),
        italic: Some(true),
        underline: Some("sng".into()),
        strike: Some(Strike::Single),
        size: Some(18.0),
        font: Some("Georgia".into()),
        ..Default::default()
    };
    red.fill = Some(Fill::Solid { color: ColorRef::rgb(deckcraft_color::Rgba::rgb(200, 10, 10)) });
    red.highlight = Some(ColorRef::rgb(deckcraft_color::Rgba::rgb(255, 255, 0)));
    let sup = RunProps { baseline: Some(0.3), ..Default::default() };
    let mut body = TextBody::from_text("x");
    body.paragraphs[0].runs = vec![Run::with("Styled", red), Run::new(" and "), Run::with("up", sup)];
    let back = html_to_body(&body_to_html(&body)).unwrap();
    let s = back.paragraphs[0].runs.iter().find(|r| r.text == "Styled").unwrap();
    assert_eq!((s.props.bold, s.props.italic), (Some(true), Some(true)));
    assert!(s.props.underline.is_some() && s.props.strike.is_some());
    assert_eq!(s.props.font.as_deref(), Some("Georgia"));
    assert!(s.props.size.is_some_and(|z| (z - 18.0).abs() < 0.1));
    assert!(matches!(&s.props.fill, Some(Fill::Solid { color }) if rgb_hex(color).as_deref() == Some("#c80a0a")));
    assert!(s.props.highlight.is_some());
    let up = back.paragraphs[0].runs.iter().find(|r| r.text == "up").unwrap();
    assert!(up.props.baseline.is_some_and(|b| b > 0.0));
}

#[test]
fn bullets_and_numbers_round_trip_with_their_levels() {
    let mut body = TextBody::default();
    let item = |t: &str, level: u8, bullet: Bullet| {
        let mut p = Paragraph::new(t);
        p.level = level;
        p.props.bullet = Some(bullet);
        p
    };
    body.paragraphs = vec![
        Paragraph::new("Intro"),
        item("dot", 0, Bullet::Char { char: "•".into() }),
        item("deeper", 1, Bullet::Char { char: "•".into() }),
        item("first", 0, Bullet::AutoNum { scheme: "arabicPeriod".into(), start_at: 1 }),
        Paragraph::new("Outro"),
    ];
    let html = body_to_html(&body);
    let back = html_to_body(&html).unwrap();
    let find = |w: &str| back.paragraphs.iter().find(|p| p.runs.iter().any(|r| r.text == w)).unwrap();
    assert!(matches!(find("dot").props.bullet, Some(Bullet::Char { .. })), "{html}");
    assert!(find("deeper").level > find("dot").level, "{html}");
    assert!(matches!(find("first").props.bullet, Some(Bullet::AutoNum { .. })), "{html}");
    assert!(find("Outro").props.bullet.is_none(), "{html}");
}

#[test]
fn oversized_text_puts_no_cut_off_html_on_the_clipboard() {
    let mut body = TextBody::from_text(&"&<🦀".repeat(1_000_000));
    body.paragraphs[0].runs[0].props.bold = Some(true);
    body.paragraphs.push(Paragraph::new("later paragraph"));
    assert!(body_to_html(&body).is_empty());
}

#[test]
fn a_huge_fragment_is_refused() {
    assert!(html_to_body(&"x".repeat(MAX_HTML + 1)).is_none());
}

#[test]
fn words_compare_without_list_labels_and_spacing() {
    assert!(same_words("Bullet one\nNumber one", "\u{f0b7}\tBullet one\r\n1.\tNumber one"));
    assert!(same_words("A & B\nC", "A & B\nC"));
    assert!(!same_words("Nope", "Hi"));
}

#[test]
fn the_payload_round_trips_and_a_damaged_one_is_ignored() {
    let clip = crate::Clipboard { plain: "hello".into(), mark: "m1".into(), text: Some(TextBody::from_text("hello")), ..Default::default() };
    let packed = pack(&clip).unwrap();
    let html = wrap("<p>hello</p>", Some(&packed));
    let back = unpack(&html).unwrap();
    assert_eq!(back.plain, "hello");
    assert_eq!(back.mark, "m1");
    let broken = html.replacen("dc1.", "dc1.!!", 1);
    assert!(unpack(&broken).is_none());
    assert!(unpack("<p>no payload</p>").is_none());
}

#[test]
fn link_targets_other_than_web_mail_and_phone_stay_out_of_copied_html() {
    let link = |url: &str| RunProps {
        link: Some(Hyperlink {
            action: Action::Url { url: url.into() },
            tooltip: String::new(),
            highlight_click: false,
            sound: None,
            stop_sound: false,
            zoom_return: None,
        }),
        ..Default::default()
    };
    let mut body = TextBody::from_text("x");
    body.paragraphs[0].runs = vec![Run::with("bad", link("javascript:alert(1)")), Run::with("good", link("https://example.org"))];
    let html = body_to_html(&body);
    assert!(!html.contains("javascript:"), "{html}");
    assert!(html.contains("https://example.org"), "{html}");
}
