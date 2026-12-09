use super::*;

#[test]
fn height_follows_text_within_limits() {
    assert_eq!(fit_height(10.0, 32.0, 220.0), 32.0);
    assert_eq!(fit_height(100.4, 32.0, 220.0), 100.0);
    assert_eq!(fit_height(500.0, 32.0, 220.0), 220.0);
    assert_eq!(fit_height(500.0, 32.0, 0.0), 500.0);
    // Предел меньше минимума — минимум.
    assert_eq!(fit_height(500.0, 40.0, 20.0), 40.0);
}

#[test]
fn paste_files_like_the_page() {
    let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(paste_is_files(&t(&["image/png", "TARGETS"])));
    // Spectacle: картинка и текст-путь — всё равно картинка.
    assert!(paste_is_files(&t(&["image/png", "text/plain"])));
    // Dolphin «Копировать»: список файлов без текста.
    assert!(paste_is_files(&t(&["text/uri-list", "application/x-kde-cutselection"])));
    assert!(paste_is_files(&t(&["x-special/gnome-copied-files", "text/plain", "text/uri-list"])));
    // Ссылка из браузера (uri-list и текст) и обычный текст — текст.
    assert!(!paste_is_files(&t(&["text/uri-list", "text/plain", "UTF8_STRING"])));
    assert!(!paste_is_files(&t(&["UTF8_STRING", "TEXT", "STRING"])));
    assert!(!paste_is_files(&[]));
}

#[test]
fn dropped_files_only_file_uris() {
    let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(file_uris(&s(&["file:///tmp/a.png", "file:///tmp/b c.txt"]), None), s(&["file:///tmp/a.png", "file:///tmp/b c.txt"]));
    assert!(file_uris(&s(&["https://example.com/"]), None).is_empty());
    assert!(file_uris(&s(&["file:///a", "https://x"]), None).is_empty());
    assert_eq!(file_uris(&[], Some("file:///home/u/x.md\r\nfile:///home/u/y.md\n")), s(&["file:///home/u/x.md", "file:///home/u/y.md"]));
    assert!(file_uris(&[], Some("/home/u/x.md")).is_empty());
    assert!(file_uris(&[], None).is_empty());
}

#[test]
fn font_family_keeps_names_gtk_knows() {
    assert_eq!(font_family("Inter, system-ui, -apple-system, \"Segoe UI\", sans-serif"), "Inter, \"Segoe UI\", sans-serif");
    assert_eq!(font_family("var(--x)"), "sans-serif");
    assert_eq!(font_family(""), "sans-serif");
    assert_eq!(font_family("'JetBrains Mono', monospace"), "\"JetBrains Mono\", monospace");
    // Ничего, что сломало бы CSS: кавычки, скобки и точка с запятой отбрасываются вместе с именем.
    assert_eq!(font_family("a;b}, Noto Sans"), "\"Noto Sans\"");
}

#[test]
fn colors_only_safe_values() {
    assert_eq!(css_color("rgb(10, 20, 30)").as_deref(), Some("rgb(10, 20, 30)"));
    assert_eq!(css_color("rgba(10, 20, 30, 0.5)").as_deref(), Some("rgba(10, 20, 30, 0.5)"));
    assert_eq!(css_color("#a1b2c3").as_deref(), Some("#a1b2c3"));
    assert_eq!(css_color("red; } * { color: blue"), None);
    assert_eq!(css_color("var(--fg)"), None);
    assert_eq!(css_color(""), None);
}

#[test]
fn css_is_transparent_and_scaled() {
    let s = Style {
        font_family: "Inter, sans-serif".into(),
        font_size: 14.0,
        font_weight: "400".into(),
        line_height: 20.0,
        color: "rgb(1, 2, 3)".into(),
        selection: "rgba(0, 0, 255, 0.3)".into(),
        ..Default::default()
    };
    let css = field_css("slvs-composer-1", &s, 1.25);
    assert!(css.contains("textview.slvs-composer-1 text { background: none; background-color: transparent; color: rgb(1, 2, 3); caret-color: rgb(1, 2, 3);"));
    assert!(css.contains("font-size: 17.50px"));
    assert!(css.contains("font-weight: 400"));
    assert!(css.contains("selection { background-color: rgba(0, 0, 255, 0.3); }"));
    assert!(css.contains("scrolledwindow.slvs-composer-1"));
}

#[test]
fn typing_signal_at_most_every_200ms() {
    let t0 = std::time::Instant::now();
    let ms = |n| t0 + std::time::Duration::from_millis(n);
    let mut th = TypingThrottle::default();
    let sent: Vec<u64> = [0, 30, 60, 199, 200, 230, 390, 400, 1500].into_iter().filter(|&n| th.hit(ms(n))).collect();
    assert_eq!(sent, [0, 200, 400, 1500]);
}

#[test]
fn events_are_json_for_the_page() {
    let js = event_js("c1", "submit", json!({ "text": "привет\n</script>\"" }));
    assert!(js.starts_with("window.__slvsNative&&window.__slvsNative({"));
    let body = js.trim_start_matches("window.__slvsNative&&window.__slvsNative(").trim_end_matches(')');
    let v: Value = serde_json::from_str(body).unwrap();
    assert_eq!(v["id"], "c1");
    assert_eq!(v["t"], "submit");
    assert_eq!(v["text"], "привет\n</script>\"");
}

#[test]
fn ops_parse_from_page_json() {
    let op: Op = serde_json::from_value(json!({
        "op": "open", "id": "c1", "rect": { "x": 1, "y": 2, "w": 300, "h": 32 },
        "style": { "fontSize": 14, "padding": [5, 8, 5, 8], "minHeight": 32, "maxHeight": 220 }
    }))
    .unwrap();
    match op {
        Op::Open { id, rect, style, text } => {
            assert_eq!(id, "c1");
            assert_eq!(rect, Rect { x: 1.0, y: 2.0, w: 300.0, h: 32.0 });
            assert_eq!(style.padding, [5.0, 8.0, 5.0, 8.0]);
            assert_eq!(style.max_height, 220.0);
            assert_eq!(text, "");
        }
        other => panic!("{other:?}"),
    }
    let op: Op = serde_json::from_value(json!({ "op": "update", "id": "c1", "visible": false, "canSendEmpty": true })).unwrap();
    assert!(matches!(op, Op::Update { visible: Some(false), can_send_empty: Some(true), rect: None, .. }));
    let op: Op = serde_json::from_value(json!({ "op": "select", "id": "c1", "start": 1, "end": 4, "text": "abcd" })).unwrap();
    assert!(matches!(op, Op::Select { start: 1, end: 4, .. }));
    let op: Op = serde_json::from_value(json!({ "op": "text", "id": "c1" })).unwrap();
    assert!(matches!(op, Op::Text { .. }));
}
