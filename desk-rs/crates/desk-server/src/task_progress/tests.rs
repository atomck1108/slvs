use super::*;
use serde_json::json;

fn line(v: Value) -> String {
    v.to_string()
}
fn assistant_tool(ts: &str, id: &str, name: &str, input: Value) -> String {
    line(json!({"type": "assistant", "timestamp": ts, "isSidechain": false,
        "message": {"role": "assistant", "stop_reason": "tool_use", "content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}}))
}
fn tool_result(ts: &str, id: &str, text: &str, extra: Option<Value>) -> String {
    let mut v = json!({"type": "user", "timestamp": ts, "isSidechain": false,
        "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "content": text}]}});
    if let Some(e) = extra {
        v["toolUseResult"] = e;
    }
    line(v)
}
fn assistant_text(ts: &str, text: &str, stop: &str) -> String {
    line(json!({"type": "assistant", "timestamp": ts,
        "message": {"role": "assistant", "stop_reason": stop, "content": [{"type": "text", "text": text}]}}))
}
fn item(text: &str, status: &str) -> ProgressItem {
    ProgressItem { text: text.into(), status: status.into() }
}
fn snap(status: &str) -> TaskSnap {
    TaskSnap { id: "t1".into(), status: status.into(), phase_status: Some("working".into()), ..Default::default() }
}
fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-11-11T10:00:00Z").unwrap().with_timezone(&Utc)
}

#[test]
fn finds_dir_for_cyrillic_and_long_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let projects = tmp.path().join("projects");
    let wt = "/home/u/Рабочий стол/work/gearsmiths/.agtx/worktrees/t1";
    let dir = projects.join(encode_project_dir(wt));
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(find_project_dir(&projects, wt), Some(dir.clone()));
    std::fs::write(dir.join("old.jsonl"), "{}\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(dir.join("new.jsonl"), "{}\n").unwrap();
    assert_eq!(latest_transcript(&dir).unwrap().file_name().unwrap(), "new.jsonl");
    // Длинный путь, хэш в имени другой (иная версия CLI) — находится по началу.
    let long = format!("/home/u/{}", "b".repeat(240));
    let other = projects.join(format!("{}-zzz", &encode_project_dir(&long)[..200]));
    std::fs::create_dir_all(&other).unwrap();
    assert_eq!(find_project_dir(&projects, &long), Some(other));
    assert_eq!(find_project_dir(&projects, "/nope"), None);
}

#[test]
fn todowrite_snapshot_and_rewrite() {
    let mut st = TranscriptState::default();
    st.feed_line(&assistant_tool("2026-11-11T09:00:00Z", "a", "TodoWrite", json!({"todos": [
        {"content": "Прочитать код", "status": "completed", "activeForm": "Читаю код"},
        {"content": "Написать тесты", "status": "in_progress", "activeForm": "Пишу тесты"},
        {"content": "Обновить README", "status": "pending", "activeForm": "Обновляю README"}]})));
    assert_eq!(st.todo_list().unwrap(), vec![item("Прочитать код", "completed"), item("Пишу тесты", "in_progress"), item("Обновить README", "pending")]);
    // Новый вызов — новый снимок целиком (список переписан).
    st.feed_line(&assistant_tool("2026-11-11T09:01:00Z", "b", "TodoWrite", json!({"todos": [{"content": "Другое", "status": "pending"}]})));
    assert_eq!(st.todo_list().unwrap(), vec![item("Другое", "pending")]);
    assert_eq!(st.last, Some(LastTurn::Tool("TodoWrite".into())));
}

#[test]
fn task_create_update_replay() {
    let mut st = TranscriptState::default();
    st.feed_line(&assistant_tool("2026-11-11T09:00:00Z", "c1", "TaskCreate", json!({"subject": "Шаг A", "description": "…"})));
    st.feed_line(&tool_result("2026-11-11T09:00:01Z", "c1", "Task #7 created successfully: Шаг A", Some(json!({"task": {"id": "7", "subject": "Шаг A"}}))));
    st.feed_line(&assistant_tool("2026-11-11T09:00:02Z", "c2", "TaskCreate", json!({"subject": "Шаг B"})));
    // Без toolUseResult — id из текста результата.
    st.feed_line(&tool_result("2026-11-11T09:00:03Z", "c2", "Task #8 created successfully: Шаг B", None));
    st.feed_line(&assistant_tool("2026-11-11T09:00:04Z", "c3", "TaskCreate", json!({"subject": "Лишний"})));
    st.feed_line(&tool_result("2026-11-11T09:00:05Z", "c3", "Task #9 created successfully: Лишний", None));
    st.feed_line(&assistant_tool("2026-11-11T09:00:06Z", "u1", "TaskUpdate", json!({"taskId": "7", "status": "completed"})));
    st.feed_line(&assistant_tool("2026-11-11T09:00:07Z", "u2", "TaskUpdate", json!({"taskId": "8", "status": "in_progress", "activeForm": "Делаю B"})));
    st.feed_line(&assistant_tool("2026-11-11T09:00:08Z", "u3", "TaskUpdate", json!({"taskId": "9", "status": "deleted"})));
    assert_eq!(st.todo_list().unwrap(), vec![item("Шаг A", "completed"), item("Делаю B", "in_progress")]);
    // TodoWrite после задач — новее, берётся он.
    st.feed_line(&assistant_tool("2026-11-11T09:00:09Z", "w", "TodoWrite", json!({"todos": [{"content": "X", "status": "pending"}]})));
    assert_eq!(st.todo_list().unwrap(), vec![item("X", "pending")]);
}

#[test]
fn reads_task_files_of_claude_code() {
    let tmp = tempfile::tempdir().unwrap();
    for (id, status, subject) in [("2", "in_progress", "Второй"), ("10", "pending", "Десятый"), ("1", "completed", "Первый")] {
        std::fs::write(tmp.path().join(format!("{id}.json")), json!({"id": id, "subject": subject, "description": "", "status": status, "blocks": [], "blockedBy": []}).to_string()).unwrap();
    }
    std::fs::write(tmp.path().join(".lock"), "").unwrap();
    assert_eq!(read_task_dir(tmp.path()).unwrap(), vec![item("Первый", "completed"), item("Второй", "in_progress"), item("Десятый", "pending")]);
    assert_eq!(read_task_dir(&tmp.path().join("nope")), None);
}

#[test]
fn plan_from_exit_plan_mode_and_plan_md() {
    let mut st = TranscriptState::default();
    st.feed_line(&assistant_tool("2026-11-11T09:00:00Z", "p", "ExitPlanMode", json!({"plan": "# Plan\n1. Первое\n2. Второе\n   - деталь\n3. Третье"})));
    assert_eq!(st.todo_list(), None);
    assert_eq!(st.plan().unwrap().len(), 3);
    let md = "## Analysis\n- файл a.rs\n\n## Plan\n1. **Добавить** модуль\n2. Тесты\n```\n1. не шаг\n```\n- [x] готово\n\n## Risks\n- риск";
    let steps = plan_steps(md);
    assert_eq!(steps.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), vec!["Добавить** модуль", "Тесты", "готово"]);
    assert_eq!(steps[2].status, "completed");
}

#[test]
fn self_estimate_markers() {
    assert_eq!(parse_marker("ПРОГРЕСС: 60% — тесты готовы, осталось README"), Some((60, Some("тесты готовы, осталось README".into()))));
    assert_eq!(parse_marker("progress: 40%"), Some((40, None)));
    assert_eq!(parse_marker("**PROGRESS:** 75% - almost"), Some((75, Some("almost".into()))));
    assert_eq!(parse_marker("Прогресс: 150%"), Some((100, None)));
    // Несколько — последняя.
    assert_eq!(parse_marker("ПРОГРЕСС: 10% — a\nтекст\nПРОГРЕСС: 30% — b"), Some((30, Some("b".into()))));
    // В блоке кода и в инлайн-коде — не считается; посреди фразы — тоже.
    assert_eq!(parse_marker("```\nПРОГРЕСС: 90% — пример\n```"), None);
    assert_eq!(parse_marker("`ПРОГРЕСС: 90%`"), None);
    assert_eq!(parse_marker("пиши ПРОГРЕСС: N% — кратко"), None);
    assert_eq!(parse_marker("ПРОГРЕСС: 20%\n```\nПРОГРЕСС: 90%\n```"), Some((20, None)));
    let mut st = TranscriptState::default();
    st.feed_line(&assistant_text("2026-11-11T09:00:00Z", "Сделал.\nПРОГРЕСС: 50% — половина", "end_turn"));
    assert_eq!(st.markers.last().unwrap().percent, 50);
    assert_eq!(st.last, Some(LastTurn::Waiting));
}

#[test]
fn instruction_injection() {
    // Транскрипт, где инструкция уже была, помечается.
    let mut st = TranscriptState::default();
    st.feed_line(&tool_result("2026-11-11T09:00:00Z", "g", &format!("description: x\n\n{SELF_ESTIMATE_INSTRUCTION}"), None));
    assert!(st.saw_instruction);
    // А сама строка инструкции — не самооценка.
    assert_eq!(parse_marker(SELF_ESTIMATE_INSTRUCTION), None);
}

#[test]
fn stage_mapping_and_percent() {
    let n = now();
    let view = AgentView::default();
    let p = compute(&snap("backlog"), &view, n);
    assert_eq!((p.percent, p.approximate, p.source.as_str()), (0, false, "phase"));
    let p = compute(&snap("planning"), &view, n);
    assert_eq!((p.percent, p.approximate), (3, true));
    let mut ready = snap("planning");
    ready.phase_status = Some("ready".into());
    assert_eq!(compute(&ready, &view, n).percent, 25);
    let todos = AgentView { todos: Some(vec![item("a", "completed"), item("b", "in_progress"), item("c", "pending"), item("d", "pending")]), ..Default::default() };
    let p = compute(&snap("running"), &todos, n);
    // 25 + 65 × 1.5/4 ≈ 49.
    assert_eq!((p.percent, p.step.as_deref(), p.current.as_deref(), p.approximate), (49, Some("1/4"), Some("b"), false));
    let mut review = snap("review");
    review.pr_number = Some(3);
    assert_eq!(compute(&review, &view, n).percent, 95);
    assert_eq!(compute(&snap("done"), &todos, n).percent, 100);
    // План без отметок — только шкала фазы, «примерно», но пункты видны.
    let plan = AgentView { plan: Some(vec![item("x", "pending"), item("y", "pending")]), ..Default::default() };
    let p = compute(&snap("running"), &plan, n);
    assert_eq!((p.percent, p.approximate, p.source.as_str(), p.items.len(), p.step), (25, true, "plan", 2, None));
}

#[test]
fn activity_hints() {
    let n = now();
    let at = |mins: i64| Some(n - chrono::Duration::minutes(mins));
    let v = |last: LastTurn, mins: i64| AgentView { last: Some(last), last_at: at(mins), ..Default::default() };
    assert_eq!(compute(&snap("running"), &v(LastTurn::Thinking, 0), n).activity_label, "думает");
    assert_eq!(compute(&snap("running"), &v(LastTurn::Tool("Bash".into()), 1), n).activity_label, "выполняет Bash");
    assert_eq!(compute(&snap("running"), &v(LastTurn::Waiting, 3), n).activity_label, "ждёт ответа · 3 мин");
    assert_eq!(compute(&snap("running"), &v(LastTurn::Thinking, 12), n).activity_label, "простаивает 12 мин");
    let mut blocked = snap("running");
    blocked.agent_state = Some("blocked".into());
    blocked.blocked_reason = Some("Разрешить Bash?".into());
    assert_eq!(compute(&blocked, &v(LastTurn::Thinking, 0), n).activity_label, "ждёт тебя: Разрешить Bash?");
    let mut exited = snap("running");
    exited.phase_status = Some("exited".into());
    assert_eq!(compute(&exited, &AgentView::default(), n).activity, "exited");
}

#[test]
fn percent_is_monotonic_unless_list_rewritten() {
    let n = now();
    let mut mem = TaskMemory::default();
    let list = |s: [&str; 3]| AgentView { todos: Some(vec![item("a", s[0]), item("b", s[1]), item("c", s[2])]), ..Default::default() };
    let mut p = compute(&snap("running"), &list(["completed", "completed", "in_progress"]), n);
    mem.settle(&mut p);
    let high = p.percent;
    // Тот же список, пункт вернули в работу — шкала не откатывается.
    let mut p = compute(&snap("running"), &list(["completed", "pending", "pending"]), n);
    mem.settle(&mut p);
    assert_eq!(p.percent, high);
    // Список переписан — новое значение, даже ниже.
    let mut p = compute(&snap("running"), &AgentView { todos: Some(vec![item("новое", "pending"), item("ещё", "pending")]), ..Default::default() }, n);
    mem.settle(&mut p);
    assert!(p.percent < high);
    // Задачу вернули из Review в Running — тоже честно ниже.
    let mut m2 = TaskMemory::default();
    let mut r = compute(&snap("review"), &AgentView::default(), n);
    m2.settle(&mut r);
    let mut back = compute(&snap("running"), &AgentView::default(), n);
    m2.settle(&mut back);
    assert_eq!(back.percent, 25);
}

#[test]
fn self_estimate_staleness_and_lowering() {
    let n = now();
    let mut mem = TaskMemory::default();
    let m = |p: u8, mins: i64| Marker { percent: p, note: Some("n".into()), at: Some(n - chrono::Duration::minutes(mins)) };
    let e = mem.estimate(Some(&m(60, 5)), true, n).unwrap();
    assert_eq!((e.percent, e.stale, e.lowered), (60, false, false));
    let e = mem.estimate(Some(&m(60, 25)), true, n).unwrap();
    // Старый маркер не перекрывает новый.
    assert_eq!(e.age_secs, 300);
    let e = mem.estimate(Some(&m(40, 1)), true, n).unwrap();
    assert_eq!((e.percent, e.lowered, e.previous), (40, true, Some(60)));
    // Новой сессии (после /clear) маркеров нет — остаётся последний.
    let e = mem.estimate(None, true, n + chrono::Duration::minutes(30)).unwrap();
    assert!(e.stale);
    let e = mem.estimate(None, false, n + chrono::Duration::minutes(30)).unwrap();
    assert!(!e.stale, "агент не работает — не «устарело»");
}

#[test]
fn incremental_tail_read() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("s.jsonl");
    // Большой «мусор» в начале, затем TodoWrite: читаем только хвост.
    let filler = assistant_text("2026-11-11T08:00:00Z", &"x".repeat(1000), "end_turn");
    let mut body = String::new();
    body.push_str(&assistant_tool("2026-11-11T08:00:00Z", "early", "TodoWrite", json!({"todos": [{"content": "старое", "status": "pending"}]})));
    body.push('\n');
    for _ in 0..50 {
        body.push_str(&filler);
        body.push('\n');
    }
    body.push_str(&assistant_tool("2026-11-11T09:00:00Z", "a", "TodoWrite", json!({"todos": [{"content": "новое", "status": "in_progress"}]})));
    body.push('\n');
    std::fs::write(&path, &body).unwrap();
    let mut c = CachedTranscript::default();
    c.refresh(&path, 8 * 1024).unwrap();
    assert_eq!(c.state.todo_list().unwrap(), vec![item("новое", "in_progress")]);
    assert_eq!(c.offset, body.len() as u64);
    let seq = c.state.seq;
    assert!(seq < 20, "прочитан только хвост: {seq} записей");
    // Дописана половина строки — не разбирается, пока не придёт конец.
    let next = assistant_text("2026-11-11T09:05:00Z", "ПРОГРЕСС: 70% — почти", "end_turn");
    let (head, tail) = next.split_at(30);
    std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(head.as_bytes()).unwrap();
    c.refresh(&path, 8 * 1024).unwrap();
    assert!(c.state.markers.is_empty());
    std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(format!("{tail}\n").as_bytes()).unwrap();
    c.refresh(&path, 8 * 1024).unwrap();
    assert_eq!(c.state.markers.last().unwrap().percent, 70);
    assert_eq!(c.state.seq, seq + 1);
    // Без изменений файл не перечитывается.
    c.refresh(&path, 8 * 1024).unwrap();
    assert_eq!(c.state.seq, seq + 1);
    // Файл переписан короче — чтение с нуля.
    std::fs::write(&path, format!("{}\n", assistant_text("2026-11-11T10:00:00Z", "ok", "end_turn"))).unwrap();
    c.refresh(&path, 8 * 1024).unwrap();
    assert!(c.state.markers.is_empty());
}
use std::io::Write;

#[test]
fn tracker_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("claude");
    let wt = tmp.path().join("Рабочий стол/proj/.agtx/worktrees/t1");
    std::fs::create_dir_all(&wt).unwrap();
    let wt_s = wt.to_string_lossy().into_owned();
    let dir = cfg.join("projects").join(encode_project_dir(&wt_s));
    std::fs::create_dir_all(&dir).unwrap();
    let sid = "11111111-2222-3333-4444-555555555555";
    let n = Utc::now();
    let ts = |m: i64| (n - chrono::Duration::minutes(m)).to_rfc3339();
    let lines = [
        line(json!({"type": "user", "timestamp": ts(10), "message": {"role": "user", "content": "/agtx:execute t1"}})),
        assistant_tool(&ts(2), "c", "TaskCreate", json!({"subject": "Один"})),
        tool_result(&ts(1), "c", "Task #1 created successfully: Один", None),
    ];
    std::fs::write(dir.join(format!("{sid}.jsonl")), lines.join("\n") + "\n").unwrap();
    let tasks_dir = cfg.join("tasks").join(sid);
    std::fs::create_dir_all(&tasks_dir).unwrap();
    std::fs::write(tasks_dir.join("1.json"), json!({"id": "1", "subject": "Один", "status": "completed"}).to_string()).unwrap();
    std::fs::write(tasks_dir.join("2.json"), json!({"id": "2", "subject": "Два", "status": "in_progress", "activeForm": "Делаю два"}).to_string()).unwrap();
    let tr = ProgressTracker::new(cfg);
    // Через `to_task`, чтобы тест не ломался от новых полей задачи.
    let task = crate::board::migrate::to_task(
        &json!({"id": "t1", "title": "T", "status": "running", "phase_status": "working", "agent_state": "working", "worktree_path": wt_s}),
        None,
    );
    tr.observe("p", std::slice::from_ref(&task));
    let changed = tr.refresh(n);
    assert_eq!(changed, vec!["p".to_string()]);
    let p = tr.get("p").remove("t1").unwrap();
    // Файлы задач полнее транскрипта: 2 пункта, один сделан.
    assert_eq!((p.step.as_deref(), p.current.as_deref(), p.source.as_str(), p.activity.as_str()), (Some("1/2"), Some("Делаю два"), "todos", "thinking"));
    assert!(p.self_estimate.is_none());
    // Повторный расчёт без изменений — не «изменилось».
    assert!(tr.refresh(n).is_empty());
    // Агент написал самооценку.
    let mut f = std::fs::OpenOptions::new().append(true).open(dir.join(format!("{sid}.jsonl"))).unwrap();
    writeln!(f, "{}", assistant_text(&ts(0), "ПРОГРЕСС: 55% — один пункт, осталось два", "tool_use")).unwrap();
    tr.refresh(n);
    let e = tr.get("p").remove("t1").unwrap().self_estimate.unwrap();
    assert_eq!((e.percent, e.note.as_deref(), e.stale), (55, Some("один пункт, осталось два"), false));
}

/// Решение о простое: долгая команда (≥ 10 мин без новых строк) — работа, даже если из параллельных
/// вызовов один уже вернулся; тишина без идущего инструмента — простой.
#[test]
fn long_tool_is_not_idle() {
    let n = now();
    let label = |st: &TranscriptState| {
        let view = AgentView { last: st.last.clone(), last_at: st.last_at, ..Default::default() };
        let p = compute(&snap("running"), &view, n);
        (p.activity, p.activity_label)
    };
    let mut st = TranscriptState::default();
    st.feed_line(&assistant_tool("2026-11-11T09:47:00Z", "t1", "Bash", json!({"command": "cargo test --workspace"})));
    st.feed_line(&assistant_tool("2026-11-11T09:47:00Z", "t2", "Read", json!({"file_path": "a.rs"})));
    st.feed_line(&tool_result("2026-11-11T09:47:01Z", "t2", "…", None));
    assert_eq!(label(&st), ("tool".into(), "выполняет Bash · 12 мин".into()));
    // Команда вернулась, модель молчит 12 мин — настоящий простой.
    st.feed_line(&tool_result("2026-11-11T09:48:00Z", "t1", "ok", None));
    assert_eq!(label(&st), ("idle".into(), "простаивает 12 мин".into()));
    // Запись «выполняется» старше 30 мин — от прерванного хода, это снова простой.
    let mut old = TranscriptState::default();
    old.feed_line(&assistant_tool("2026-11-11T09:20:00Z", "t3", "Bash", json!({"command": "sleep 1"})));
    assert_eq!(label(&old).0, "idle");
    // Конец ответа снимает висящие вызовы.
    old.feed_line(&assistant_text("2026-11-11T09:59:00Z", "Готово.", "end_turn"));
    assert_eq!(old.last, Some(LastTurn::Waiting));
}
