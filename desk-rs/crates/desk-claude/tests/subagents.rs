//! Субагенты (Task/Agent): элементы с `parent_tool_use_id` — в ленту своей карточки, разрешение — с
//! именем субагента, история — из `<id>/subagents/agent-*.jsonl`.

mod common;

use std::collections::VecDeque;

use common::*;
use desk_claude::history::{load_subagents, subagent_items, HistoryCache};
use desk_claude::transcript::Transcript;
use desk_claude::{ChatItem, PermissionAnswer, SessionEvent, ToolStatus};
use serde_json::{json, Value};

fn parent_of<'a>(items: &'a [ChatItem], id: &str) -> Option<&'a str> {
    items.iter().find_map(|i| match i {
        ChatItem::Tool { id: x, parent_id, .. } if x == id => Some(parent_id.as_deref()),
        _ => None,
    })?
}

fn tool(items: &[ChatItem], pred: impl Fn(&str, &Value) -> bool) -> &ChatItem {
    items.iter().find(|i| matches!(i, ChatItem::Tool { name, input, .. } if pred(name, input))).expect("нет вызова")
}

fn tool_id(item: &ChatItem) -> String {
    item.id().to_string()
}

fn texts_of(items: &[ChatItem], parent: Option<&str>) -> Vec<String> {
    items
        .iter()
        .filter_map(|i| match i {
            ChatItem::Assistant { text, parent_id, .. } if parent_id.as_deref() == parent => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// Разбор ответов с `parent_tool_use_id`: текст и инструменты субагента получают `parent_id` его вызова,
/// фоновый запуск остаётся «идёт» до уведомления, подпись разрешения — описание задачи субагента.
#[test]
fn transcript_keeps_subagent_items_under_their_call() {
    let mut t = Transcript::new();
    let mut q = VecDeque::new();
    t.apply_assistant(
        &json!([
            { "type": "tool_use", "id": "A", "name": "Agent", "input": { "description": "Тесты", "subagent_type": "general-purpose" } },
            { "type": "tool_use", "id": "B", "name": "Task", "input": { "description": "Фон", "run_in_background": true } }
        ]),
        "m1",
        None,
        &mut q,
        None,
    );
    t.apply_assistant(&json!([{ "type": "text", "text": "работаю" }, { "type": "tool_use", "id": "b1", "name": "Bash", "input": {} }]), "m2", Some("A"), &mut q, None);
    t.apply_assistant(&json!([{ "type": "tool_use", "id": "N", "name": "Agent", "input": { "description": "Вложенный" } }]), "m3", Some("A"), &mut q, None);
    t.apply_assistant(&json!([{ "type": "text", "text": "глубже" }]), "m4", Some("N"), &mut q, None);
    assert_eq!(parent_of(&t.items, "b1"), Some("A"));
    assert_eq!(parent_of(&t.items, "N"), Some("A"));
    assert_eq!(texts_of(&t.items, Some("A")), ["работаю"]);
    assert_eq!(texts_of(&t.items, Some("N")), ["глубже"]);
    assert!(texts_of(&t.items, None).is_empty(), "текст субагента не попадает в ленту родителя");

    // Модель — по первому ответу субагента; второй раз не меняется.
    assert!(t.subagent_model("A", "claude-sonnet-5-5").is_some());
    assert!(t.subagent_model("A", "claude-haiku-5-5").is_none());
    assert!(t.subagent_model("b1", "x").is_none(), "у обычного инструмента сведений о субагенте нет");

    // Фоновый запуск: «идёт», agentId запомнен; конец — уведомлением.
    let launched = t.apply_user(
        &json!([{ "type": "tool_result", "tool_use_id": "B", "content": "Async agent launched successfully.\nagentId: abc123 (internal ID)" }]),
        "u1",
        false,
        None,
        None,
    );
    match &launched[0] {
        ChatItem::Tool { status: ToolStatus::Running, result: None, subagent: Some(s), .. } => {
            assert!(s.background);
            assert_eq!(s.agent_id.as_deref(), Some("abc123"));
        }
        other => panic!("фоновый запуск: {other:?}"),
    }
    let done = t.finish_subagent("B", true, Some("итог".into()), Some("2026-12-02T10:00:00.000Z")).unwrap();
    assert!(matches!(&done, ChatItem::Tool { status: ToolStatus::Ok, result: Some(r), end_ts: Some(_), .. } if r == "итог"));
    assert!(t.finish_subagent("B", false, None, None).is_none(), "законченный не переписывается");

    // Разрешение: по вызову внутри ленты субагента или по agent_id фонового.
    assert_eq!(t.subagent_label(Some("b1"), None).as_deref(), Some("Тесты"));
    assert_eq!(t.subagent_label(Some("zzz"), Some("abc123")).as_deref(), Some("Фон"));
    assert_eq!(t.subagent_label(Some("A"), None), None, "вызов верхнего уровня — не субагент");
}

/// История: ленты из `subagents/` встают сразу за своим вызовом (вложенная — внутри ленты родителя),
/// фоновый законченный субагент получает итог и модель.
#[test]
fn history_attaches_subagent_logs() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("11111111-2222-4333-8444-555555555555.jsonl");
    let line = |v: Value| format!("{v}\n");
    let mut text = String::new();
    text += &line(json!({ "type": "user", "uuid": "u0", "parentUuid": null, "timestamp": "2026-12-02T10:00:00Z", "message": { "role": "user", "content": "начни" } }));
    text += &line(json!({ "type": "assistant", "uuid": "a1", "parentUuid": "u0", "timestamp": "2026-12-02T10:00:01Z", "message": { "id": "m1", "role": "assistant", "content": [
        { "type": "tool_use", "id": "T1", "name": "Agent", "input": { "description": "Первый" } },
        { "type": "tool_use", "id": "T2", "name": "Agent", "input": { "description": "Фоновый", "run_in_background": true } } ] } }));
    text += &line(json!({ "type": "user", "uuid": "u1", "parentUuid": "a1", "timestamp": "2026-12-02T10:00:02Z", "message": { "role": "user", "content": [
        { "type": "tool_result", "tool_use_id": "T2", "content": "Async agent launched successfully.\nagentId: bg1" } ] } }));
    text += &line(json!({ "type": "user", "uuid": "u2", "parentUuid": "u1", "timestamp": "2026-12-02T10:00:09Z", "message": { "role": "user", "content": [
        { "type": "tool_result", "tool_use_id": "T1", "content": "первый готов" } ] } }));
    text += &line(json!({ "type": "assistant", "uuid": "a2", "parentUuid": "u2", "timestamp": "2026-12-02T10:00:10Z", "message": { "id": "m2", "role": "assistant", "content": [{ "type": "text", "text": "Готово." }] } }));
    std::fs::write(&main, text).unwrap();
    let sub = dir.path().join("11111111-2222-4333-8444-555555555555/subagents");
    std::fs::create_dir_all(&sub).unwrap();
    let agent = |id: &str, tool: &str, finished: bool, lines: Vec<Value>| {
        std::fs::write(sub.join(format!("agent-{id}.meta.json")), json!({ "toolUseId": tool, "finished": finished, "requestShape": if id == "bg1" { "background" } else { "foreground" } }).to_string()).unwrap();
        std::fs::write(sub.join(format!("agent-{id}.jsonl")), lines.into_iter().map(line).collect::<String>()).unwrap();
    };
    let msg = |uuid: &str, ts: &str, kind: &str, content: Value| {
        json!({ "type": kind, "uuid": uuid, "isSidechain": true, "timestamp": ts, "message": { "role": kind, "model": "claude-haiku-5-5", "content": content } })
    };
    agent("f1", "T1", true, vec![
        msg("s0", "2026-12-02T10:00:01Z", "user", json!("задание")),
        msg("s1", "2026-12-02T10:00:02Z", "assistant", json!([{ "type": "text", "text": "ищу" }, { "type": "tool_use", "id": "g1", "name": "Grep", "input": { "pattern": "x" } }])),
        msg("s2", "2026-12-02T10:00:03Z", "user", json!([{ "type": "tool_result", "tool_use_id": "g1", "content": "нашла" }])),
        msg("s3", "2026-12-02T10:00:04Z", "assistant", json!([{ "type": "tool_use", "id": "N1", "name": "Agent", "input": { "description": "Вложенный" } }])),
        msg("s4", "2026-12-02T10:00:08Z", "user", json!([{ "type": "tool_result", "tool_use_id": "N1", "content": "вложенный готов" }])),
    ]);
    agent("f2", "N1", true, vec![msg("n0", "2026-12-02T10:00:05Z", "user", json!("глубже")), msg("n1", "2026-12-02T10:00:06Z", "assistant", json!([{ "type": "text", "text": "вложенный готов" }]))]);
    agent("bg1", "T2", true, vec![msg("b0", "2026-12-02T10:00:01Z", "user", json!("фон")), msg("b1", "2026-12-02T10:00:30Z", "assistant", json!([{ "type": "text", "text": "фон закончил" }]))]);

    let (items, _) = HistoryCache::new().load(&main, None).unwrap();
    let ids: Vec<&str> = items.iter().map(ChatItem::id).collect();
    let pos = |id: &str| ids.iter().position(|x| *x == id).unwrap_or_else(|| panic!("нет {id} в {ids:?}"));
    // Порядок: вызов, за ним лента его субагента (вложенная — за своим вызовом), потом остальное.
    assert!(pos("T1") < pos("g1") && pos("g1") < pos("N1") && pos("N1") < pos("a:n1:0") && pos("a:n1:0") < pos("T2"));
    assert_eq!(parent_of(&items, "g1"), Some("T1"));
    assert_eq!(parent_of(&items, "N1"), Some("T1"));
    assert_eq!(texts_of(&items, Some("N1")), ["вложенный готов"]);
    assert_eq!(texts_of(&items, None), ["Готово."], "в ленте родителя только его ответ");
    assert!(!items.iter().any(|i| matches!(i, ChatItem::User { text, .. } if text == "задание")), "задание субагента не показываем");
    match items.iter().find(|i| i.id() == "T2").unwrap() {
        ChatItem::Tool { status: ToolStatus::Ok, result: Some(r), end_ts: Some(end), subagent: Some(s), .. } => {
            assert_eq!(r, "фон закончил");
            assert_eq!(end, "2026-12-02T10:00:30Z");
            assert!(s.background);
            assert_eq!(s.model.as_deref(), Some("claude-haiku-5-5"));
        }
        other => panic!("фоновый: {other:?}"),
    }
    // Кэш: неизменный файл субагента не перечитывается, дописанный — перечитывается.
    let cache = HistoryCache::new();
    let first = cache.load(&main, None).unwrap().0;
    let log = sub.join("agent-f2.jsonl");
    let stamp = std::fs::metadata(&log).unwrap().modified().unwrap();
    let same_len = std::fs::read_to_string(&log).unwrap().replace("вложенный готов", "ВЛОЖЕННЫЙ ГОТОВ");
    std::fs::write(&log, &same_len).unwrap();
    std::fs::File::options().write(true).open(&log).unwrap().set_modified(stamp).unwrap();
    let (again, how) = cache.load(&main, None).unwrap();
    assert_eq!(how, desk_claude::history::HistoryRead::Cached);
    assert_eq!(again, first, "файл с тем же размером и временем не читается");
    std::fs::write(&log, format!("{same_len}{}", line(msg("n2", "2026-12-02T10:00:07Z", "assistant", json!([{ "type": "text", "text": "ещё" }]))))).unwrap();
    let (fresh, how) = cache.load(&main, None).unwrap();
    assert_eq!(how, desk_claude::history::HistoryRead::Cached, "главный транскрипт не менялся");
    assert_eq!(texts_of(&fresh, Some("N1")), ["ВЛОЖЕННЫЙ ГОТОВ", "ещё"]);
    // Нет папки субагентов — как раньше.
    assert!(load_subagents(&dir.path().join("нет"), None).is_empty());
    let (only, model) = subagent_items("", "T", None);
    assert!(only.is_empty() && model.is_none());
}

/// Живой поток поддельного CLI: два параллельных субагента, вложенный, фоновый, разрешение от субагента;
/// после хода история из транскрипта даёт те же карточки.
#[tokio::test]
async fn live_subagents_and_history() {
    let env = Env::with(vec![("FAKE_CLAUDE_TRANSCRIPT".into(), "1".into())]);
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    assert!(matches!(rx.recv().await, Some(SessionEvent::Snapshot { .. })));
    env.manager.send(&state.id, "subagents 10", None, &[]).unwrap();

    let card = until_item(&mut rx, "разрешение субагента", |i| matches!(i, ChatItem::Permission { .. })).await;
    let ChatItem::Permission { id: perm, subagent, tool_name, .. } = &card else { unreachable!() };
    assert_eq!(tool_name, "Bash");
    assert_eq!(subagent.as_deref(), Some("Проверить тесты веба"));
    env.manager.answer_permission(&state.id, perm, PermissionAnswer::Allow { remember: None, answers: None, mode: None }).unwrap();
    until_item(&mut rx, "итог хода", |i| matches!(i, ChatItem::Result { .. })).await;

    let session = env.manager.get(&state.id).unwrap();
    let items = session.items();
    let t1 = tool_id(tool(&items, |n, i| n == "Agent" && i["description"] == "Проверить тесты веба"));
    let t2 = tool_id(tool(&items, |n, i| n == "Agent" && i["description"] == "Найти разбор parent_tool_use_id"));
    let t3 = tool_id(tool(&items, |n, i| n == "Agent" && i["run_in_background"] == true));
    let nested = tool_id(tool(&items, |n, i| n == "Agent" && i["description"] == "Разобрать history.rs"));
    let check = |items: &[ChatItem], live: bool| {
        // Каждый вызов — одной строкой: ни живой поток, ни история не дублируют инструменты субагентов.
        let mut ids: Vec<&str> = items.iter().filter(|i| matches!(i, ChatItem::Tool { .. })).map(ChatItem::id).collect();
        let total = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), total, "повтор вызова (live={live})");
        assert_eq!(items.iter().filter(|i| matches!(i, ChatItem::Tool { name, .. } if name == "Read")).count(), 1, "Read вложенного (live={live})");
        for t in [&t1, &t2, &t3] {
            assert_eq!(parent_of(items, t), None, "вызов {t} — в ленте родителя");
        }
        assert_eq!(parent_of(items, &nested), Some(t2.as_str()), "вложенный — в ленте второго");
        assert_eq!(parent_of(items, &tool_id(tool(items, |n, _| n == "Grep"))), Some(t2.as_str()));
        assert_eq!(parent_of(items, &tool_id(tool(items, |n, _| n == "Read"))), Some(nested.as_str()));
        assert_eq!(parent_of(items, &tool_id(tool(items, |n, _| n == "Bash"))), Some(t1.as_str()));
        assert_eq!(texts_of(items, Some(&t1)), ["Запускаю проверки.", "typecheck зелёный, тесты прошли."]);
        assert_eq!(texts_of(items, Some(&t3)), ["Заметки собраны: три файла, ничего срочного."]);
        assert_eq!(texts_of(items, Some(&nested)).len(), 1);
        assert_eq!(texts_of(items, None).last().map(String::as_str), Some("Субагенты закончили: проверки прошли, места разбора найдены, заметки собраны."));
        match items.iter().find(|i| i.id() == t3).unwrap() {
            ChatItem::Tool { status: ToolStatus::Ok, result: Some(r), subagent: Some(s), .. } => {
                assert_eq!(r, "Заметки собраны: три файла, ничего срочного.", "live={live}");
                assert!(s.background);
            }
            other => panic!("фоновый (live={live}): {other:?}"),
        }
        match items.iter().find(|i| i.id() == t2).unwrap() {
            ChatItem::Tool { status: ToolStatus::Ok, subagent: Some(s), .. } => assert_eq!(s.model.as_deref(), Some("claude-haiku-5-5")),
            other => panic!("второй (live={live}): {other:?}"),
        }
    };
    check(&items, true);
    assert_eq!(session.last_assistant_text().as_deref(), Some("Субагенты закончили: проверки прошли, места разбора найдены, заметки собраны."));

    let sdk = session.state().sdk_session_id.unwrap();
    let history = env.manager.history(&sdk, Some(&session.state().cwd)).await;
    check(&history, false);
}
