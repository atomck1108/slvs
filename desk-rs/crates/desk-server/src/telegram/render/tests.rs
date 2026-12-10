use super::markdown::fence_line;
use super::card::budget_raise;
use super::*;

#[test]
fn curator_markdown_to_html() {
    let h = md_html("# Итог\n- **готово** `a<b` и [PR](https://x.y/1?a=1&b=2)\n```rust\nlet x = 1 < 2;\n```\nконец `хвост");
    assert_eq!(h, "<b>Итог</b>\n• <b>готово</b> <code>a&lt;b</code> и <a href=\"https://x.y/1?a=1&amp;b=2\">PR</a>\n<pre>let x = 1 &lt; 2;</pre>\nконец `хвост");
    assert_eq!(md_html("<script>"), "&lt;script&gt;");
}

#[test]
fn long_markdown_splits_with_balanced_fences() {
    let md = format!("начало\n```\n{}\n```\nконец", (0..400).map(|i| format!("строка {i}")).collect::<Vec<_>>().join("\n"));
    let parts = chunks(&md, 1000);
    assert!(parts.len() > 3, "{}", parts.len());
    for p in &parts {
        assert!(units(p) <= 1000, "{}", units(p));
        assert_eq!(p.lines().filter(|l| fence_line(l)).count() % 2, 0, "{p}");
    }
    assert_eq!(chunks(&"я".repeat(5000), 3900).len(), 2);
}

#[test]
fn masks_secrets() {
    let s = mask("curl -H 'Authorization: Bearer abcdefgh12345678' https://u:pw@host/x?a=1 API_KEY=sk-live-1234567890abcdefgh", &[]);
    assert!(!s.contains("abcdefgh12345678") && !s.contains(":pw@") && !s.contains("sk-live"), "{s}");
    assert!(s.contains("curl") && s.contains("https://u:•••@host/x"), "{s}");
    let s = mask("export GITHUB_TOKEN=ghp_AAAAbbbbCCCC1111dddd2222", &[]);
    assert_eq!(s, "export GITHUB_TOKEN=•••");
    let s = mask("бот 123456789:AAHfiqksKZ8WmR2zSjiQ7_v4TMAKdiHm9T0 ок", &[]);
    assert_eq!(s, "бот ••• ок");
    // Обычные команды и пути остаются.
    let plain = "cargo test -p desk-server && git push origin claude/desk-rust /home/user/Gearsmiths/scripts/city/city_generator.gd";
    assert_eq!(mask(plain, &[]), plain);
    assert_eq!(mask("ключ q1w2e3r4t5", &["q1w2e3r4t5"]), "ключ •••");
}

/// Вид карточки, о котором Telegram ничего не знает, берёт кнопки у push на телефон.
#[test]
fn redmine_card_uses_push_buttons() {
    let req = crate::claude_api::ApprovalRequest {
        request_id: "rm1".into(),
        session_id: String::new(),
        project_id: "bothub".into(),
        task_key: None,
        session_title: String::new(),
        tool_name: "Redmine".into(),
        what: "Сменить статус #123".into(),
        url: "#/tasks".into(),
        tag: "t".into(),
        model: None,
        dangerous: false,
        detail: String::new(),
        ..Default::default()
    };
    let mut a = Approval::from_request(&req, "Bothub".into());
    a.kind = ApprovalKind::Redmine;
    let r = render(&a, &[], &Picks::new(), false, DangerMode::Confirm, "", &[]);
    assert!(r.text.contains("Сменить статус #123"), "{}", r.text);
    let labels: Vec<&str> = r.rows[0].iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(labels, ["Подтвердить", "Отмена"]);
    assert_eq!(r.rows[0][0].1, Act::Decide("rm1".into(), "allow".into()));
}

/// Запрос, который сессия умеет запомнить: «Разрешать всегда» отдельной строкой и что запомнит.
/// У опасного и у запроса без того, что запомнить, кнопки нет.
#[test]
fn tool_card_offers_allow_always() {
    let req = crate::claude_api::ApprovalRequest {
        request_id: "aa1".into(),
        project_id: "slvs".into(),
        tool_name: "Bash".into(),
        what: "Bash: cargo test".into(),
        detail: "cargo test".into(),
        input: serde_json::json!({ "command": "cargo test" }),
        can_remember: true,
        remember_label: vec!["cargo test".into()],
        ..Default::default()
    };
    let a = Approval::from_request(&req, "S.L.V.S.".into());
    let r = render(&a, &[], &Picks::new(), false, DangerMode::Confirm, "", &[]);
    let labels: Vec<Vec<&str>> = r.rows.iter().map(|row| row.iter().map(|(l, _)| l.as_str()).collect()).collect();
    assert_eq!(labels, [vec!["Разрешить", "Отклонить"], vec!["Разрешать всегда"]]);
    assert_eq!(r.rows[1][0].1, Act::Decide("aa1".into(), "allow_always".into()));
    assert!(r.text.contains("запомнит для проекта: cargo test"), "{}", r.text);
    let push = crate::approvals::push_new_payload(&a);
    assert_eq!(push["actions"][2]["action"], "allow_always");

    let plain = Approval::from_request(&crate::claude_api::ApprovalRequest { can_remember: false, remember_label: vec![], ..req.clone() }, "S.L.V.S.".into());
    let r = render(&plain, &[], &Picks::new(), false, DangerMode::Confirm, "", &[]);
    assert_eq!(r.rows.len(), 1, "{:?}", r.rows);
    let danger = Approval::from_request(&crate::claude_api::ApprovalRequest { dangerous: true, ..req }, "S.L.V.S.".into());
    assert!(!danger.can_remember);
    let r = render(&danger, &[], &Picks::new(), false, DangerMode::Confirm, "", &[]);
    assert!(r.rows.iter().flatten().all(|(_, act)| !matches!(act, Act::Decide(_, d) if d == "allow_always")), "{:?}", r.rows);
}

fn tool(id: &str, tool: &str, input: serde_json::Value) -> Approval {
    let req = crate::claude_api::ApprovalRequest {
        request_id: id.into(),
        session_id: "s1".into(),
        project_id: "slvs".into(),
        task_key: Some("board:t3".into()),
        session_title: "Задача · Поле ввода".into(),
        tool_name: tool.into(),
        what: format!("{tool}: …"),
        url: "#/p/slvs/t/board%3At3".into(),
        detail: input.get("command").and_then(|c| c.as_str()).unwrap_or("").into(),
        input,
        ..Default::default()
    };
    let task = crate::board::store::Task { number: 3, title: "Поле ввода чата не зависит от нагрузки".into(), status: "running".into(), ..Default::default() };
    Approval::from_request(&req, "S.L.V.S.".into()).with_origin(Some(&task), false)
}

fn show(a: &Approval) -> Rendered {
    render(a, &[], &Picks::new(), false, DangerMode::Confirm, "", &[])
}

/// Длинная команда — в блоке кода в пределах лимита, обрезка по слову и с пометкой.
#[test]
fn update_card_escaped_limited_and_blocked() {
    use crate::update::{CheckResult, UpdateCommit};
    let commits: Vec<UpdateCommit> = (0..20).map(|i| UpdateCommit { sha: format!("{i:07}abcdef"), subject: format!("<b>правка {i}</b> {}", "длинно ".repeat(60)) }).collect();
    let c = CheckResult { available: true, current: "1111111aaaa".into(), latest: "2222222bbbb".into(), branch: "main".into(), commits, count: 57, ..Default::default() };
    let r = update_card(&c, None, false, "", &[]);
    let v = visible(&r.text);
    assert!(units(&v) <= LIMIT - 150, "{}", units(&v));
    assert!(r.text.contains("&lt;b&gt;правка 0") && !r.text.contains("<b>"), "{}", r.text);
    assert!(v.contains("Установлена: 1111111 → новая: 2222222 (ветка main)") && v.contains("…и ещё 49"), "{v}");
    assert_eq!(v.matches("• ").count(), UPDATE_COMMITS);
    assert_eq!(r.rows, vec![vec![("⬆️ Обновить".to_string(), Act::Update), ("Позже".to_string(), Act::Later)]]);
    // Кнопкой нельзя — причина и только «Позже»; после сбоя — «Повторить».
    let b = update_card(&c, Some("В клоне есть незакоммиченные правки"), false, "", &[]);
    assert!(visible(&b.text).contains("Кнопкой не обновить: В клоне есть незакоммиченные правки"));
    assert_eq!(b.rows, vec![vec![("Позже".to_string(), Act::Later)]]);
    assert_eq!(update_card(&c, None, true, "", &[]).rows[0][0].0, "🔄 Повторить");
    let failed = update_failed("Сборка завершилась с кодом 3", &["<x> & y".into()], Some("/d/logs/u.log"), &[]);
    assert!(failed.contains("<pre>&lt;x&gt; &amp; y</pre>") && failed.contains("Журнал: /d/logs/u.log"), "{failed}");
    assert_eq!(short("abc"), "abc");
}

/// Готовая сборка: версии и заметки релиза; менеджер пакетов — команда без «Обновить».
#[test]
fn release_card_shows_version_notes_and_command() {
    use crate::update::CheckResult;
    let c = CheckResult { available: true, current: "0.1.11".into(), latest: "0.1.12".into(), kind: "nsis".into(), notes: "<i>Исправления</i>".into(), ..Default::default() };
    let r = update_card(&c, None, false, "", &[]);
    let v = visible(&r.text);
    assert!(v.contains("Установлена: 0.1.11 → новая: 0.1.12") && r.text.contains("&lt;i&gt;Исправления"), "{v}");
    assert_eq!(r.rows[0][0], ("⬆️ Обновить".to_string(), Act::Update));
    let brew = CheckResult { kind: "brew".into(), command: Some("brew upgrade --cask slvs".into()), ..c };
    let r = update_card(&brew, None, false, "", &[]);
    assert!(visible(&r.text).contains("brew upgrade --cask slvs"));
    assert_eq!(r.rows, vec![vec![("Позже".to_string(), Act::Later)]]);
    assert_eq!(short("0.1.12-3-gabc1234"), "0.1.12-3-gabc1234");
}

#[test]
fn long_command_fits_telegram_limit() {
    let words: Vec<String> = (0..900).map(|i| format!("step{i}")).collect();
    let cmd = words.join(" && ");
    let r = show(&tool("b2", "Bash", serde_json::json!({ "command": cmd })));
    let v = visible(&r.text);
    assert!(units(&v) <= LIMIT - 150, "{}", units(&v));
    assert!(r.text.contains("<pre><code class=\"language-bash\">step0 &amp;&amp; step1"), "{}", &r.text[..300]);
    let shown = v.split("\n… ещё ").next().unwrap();
    let last = shown.split_whitespace().last().unwrap();
    assert!(last == "&&" || words.iter().any(|w| w == last), "обрезано посреди слова: «{last}»");
    assert!(v.contains("зн. — целиком в панели"), "{v}");
    // Строки после команды не потерялись.
    assert!(v.contains("Почему спрашивают вас:") && v.contains("Если разрешить:"));
}

#[test]
fn edit_write_fetch_show_the_point() {
    let e = show(&tool("e1", "Edit", serde_json::json!({ "file_path": "/w/src/Chat.tsx", "old_string": "const a = 1;", "new_string": "const a = <b>2</b>;" })));
    let v = visible(&e.text);
    assert!(v.contains("Просит: Edit — изменить файл Chat.tsx") && v.contains("Файл: /w/src/Chat.tsx"), "{v}");
    assert!(e.text.contains("<pre><code class=\"language-diff\">- const a = 1;\n+ const a = &lt;b&gt;2&lt;/b&gt;;</code></pre>"), "{}", e.text);
    assert!(v.contains("Если разрешить: в файле строки «-» заменятся на «+»."), "{v}");
    let w = visible(&show(&tool("w1", "Write", serde_json::json!({ "file_path": "/w/notes.md", "content": "a\nb\nc" }))).text);
    assert!(w.contains("Просит: Write — записать файл notes.md") && w.contains("Файл: /w/notes.md · 3 строк") && w.contains("a\nb\nc"), "{w}");
    let f = visible(&show(&tool("f1", "WebFetch", serde_json::json!({ "url": "https://docs.rs/teloxide", "prompt": "лимит длины сообщения" }))).text);
    assert!(f.contains("Адрес: https://docs.rs/teloxide") && f.contains("Что ищет: лимит длины сообщения"), "{f}");
    let m = visible(&show(&tool("m1", "mcp__web__fetch_url", serde_json::json!({ "url": "https://example.org" }))).text);
    assert!(m.contains("Просит: mcp__web__fetch_url — вызвать mcp__web__fetch_url") && m.contains("\"url\": \"https://example.org\""), "{m}");
}

/// Опасное: кнопки и подтверждение — как прежде.
#[test]
fn danger_buttons_unchanged() {
    let mut a = tool("d1", "Bash", serde_json::json!({ "command": "git push --force" }));
    a.danger = true;
    let labels = |r: &Rendered| r.rows.iter().flatten().map(|(l, _)| l.clone()).collect::<Vec<_>>();
    assert_eq!(labels(&show(&a)), ["Разрешить…", "Отклонить"]);
    assert_eq!(show(&a).rows[0][0].1, Act::Confirm("d1".into()));
    let c = render(&a, &[], &Picks::new(), true, DangerMode::Confirm, "", &[]);
    assert_eq!(labels(&c), ["Да, точно разрешить", "Отмена"]);
    assert!(c.text.contains("Точно разрешить?"));
    assert_eq!(labels(&render(&a, &[], &Picks::new(), false, DangerMode::Off, "", &[])), ["Отклонить"]);
}

/// Вопрос агента: все вопросы, варианты с описаниями, кнопки; выбор отмечен; ответы — когда отвечены все.
#[test]
fn agent_questions_in_full() {
    let input = serde_json::json!({ "questions": [
        { "header": "Хранилище", "question": "Где хранить историю уведомлений?", "options": [
            { "label": "telegram.json", "description": "рядом с токеном" }, { "label": "Отдельный файл", "description": "jsonl" }, { "label": "Не хранить", "description": "" } ] },
        { "question": "Какие виды слать?", "multiSelect": true, "options": [ { "label": "Bash" }, { "label": "Edit" } ] } ] });
    let mut a = tool("q1", "AskUserQuestion", input);
    a.kind = ApprovalKind::Question;
    let mut picks = Picks::new();
    picks.insert(1, vec!["Edit".into()]);
    let r = render(&a, &[], &picks, false, DangerMode::Confirm, "", &[]);
    let v = visible(&r.text);
    for s in ["Вопросов: 2", "1. [Хранилище] Где хранить историю уведомлений?", "• telegram.json — рядом с токеном", "• Отдельный файл — jsonl", "• Не хранить", "2. Какие виды слать?", "(можно выбрать несколько)", "✓ Edit", "• Bash"] {
        assert!(v.contains(s), "нет «{s}»: {v}");
    }
    let all: Vec<(String, Act)> = r.rows.iter().flatten().cloned().collect();
    assert!(all.contains(&("1: Отдельный файл".into(), Act::Pick("q1".into(), 0, 1))), "{all:?}");
    assert!(all.contains(&("2: ✓ Edit".into(), Act::Pick("q1".into(), 1, 1))), "{all:?}");
    assert!(all.contains(&("1: ✍ Свой ответ".into(), Act::Custom("q1".into(), 0))));
    assert!(all.contains(&("Отправить ответы".into(), Act::Submit("q1".into()))));
    let qs = questions(&a.input);
    assert_eq!(answers_of(&qs, &picks), None, "на первый ещё не ответили");
    picks.insert(0, vec!["telegram.json".into()]);
    picks.get_mut(&1).unwrap().push("Bash".into());
    let got = answers_of(&qs, &picks).unwrap();
    assert_eq!(got["Где хранить историю уведомлений?"], "telegram.json");
    assert_eq!(got["Какие виды слать?"], "Edit, Bash");
}

/// Секреты скрыты до разметки, `<` и `&` экранированы, текст вопроса «Нужны решения» не режется на 300.
#[test]
fn secrets_masked_and_html_escaped() {
    let r = show(&tool("s1", "Bash", serde_json::json!({ "command": "curl -H 'Authorization: Bearer abcdefgh12345678' 'https://x/?a=1&b=<2>'" })));
    assert!(!r.text.contains("abcdefgh12345678") && r.text.contains("Authorization: •••"), "{}", r.text);
    assert!(r.text.contains("a=1&amp;b=&lt;2&gt;"), "{}", r.text);
    let req = crate::claude_api::ApprovalRequest { request_id: "dg".into(), tool_name: "Нужны решения (1)".into(), ..Default::default() };
    let mut d = Approval::from_request(&req, "S.L.V.S.".into());
    d.kind = ApprovalKind::Digest;
    let text = format!("{} конец", "длинный вопрос ".repeat(40));
    let q = crate::board::decisions::Question::new("slvs", "S.L.V.S.", Target::Task { task: "t1".into() }, "#3 Поле", text.clone());
    let v = visible(&render(&d, &[q], &Picks::new(), false, DangerMode::Confirm, "", &[]).text);
    assert!(v.contains(text.trim()), "{v}");
}

#[test]
fn budget_label() {
    assert_eq!(budget_raise("Задача #3 потратила бюджет $5.00 ($5.10): продолжить (+$2.50) / остановить").as_deref(), Some("$2.50"));
}

#[test]
fn visible_unescapes_once_and_inverts_esc() {
    assert_eq!(visible("<b>a &amp;lt; b</b> &lt;x&gt; &amp; &"), "a &lt; b <x> & &");
    let raw = "a&b <c> &amp; &lt;";
    assert_eq!(visible(&esc(raw)), raw);
}
