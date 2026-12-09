//! План, записи, передача дел, активный режим и сжатие контекста куратора и агентов доски.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use crate::claude_api::*;
use crate::Desk;

use super::autopilot::{self, Block};
use super::memory::{self, Agent, CLASSIFY_RULE, HANDOFF_OPEN, PLAN_OPEN};
use super::tests::{env_board, env_conf, env_with, new_task, settle, Env};
use super::{context, engine, mcp, session, Caller, Role};

fn curator() -> Caller {
    Caller { project: "mega".into(), role: Role::Curator, chat: None }
}

async fn tool(d: &Arc<Desk>, name: &str, args: Value) -> anyhow::Result<Value> {
    mcp::call(d, &curator(), name, &args).await
}

fn plan(e: &Env) -> memory::Plan {
    e.desk.board.memory.get("mega", &Agent::Curator).plan
}

fn msg(text: &str) -> OutgoingMessage {
    OutgoingMessage { display_text: text.into(), with_context: false, prompt: text.into(), images: vec![], attachments: vec![] }
}

/// Сообщение владельца куратору тем же путём, что чат панели.
async fn owner(e: &Env, sid: &str, text: &str) -> String {
    let s = e.fake.session(sid).unwrap();
    let (to, m) = session::owner_message(&e.desk, &s, msg(text)).await;
    e.desk.claude().send(&to, m).await.unwrap();
    to
}

fn last_sent(e: &Env, sid: &str) -> String {
    e.fake.sent_to(sid).last().cloned().unwrap_or_default()
}

fn set_session(e: &Env, sid: &str, f: impl FnOnce(&mut SessionState)) {
    let mut list = e.fake.sessions.lock().unwrap();
    f(list.iter_mut().find(|s| s.id == sid).unwrap());
}

const DIRS: [&str; 3] = ["Починить зависание доски на сортировке", "Довести PR #350 до слияния", "Разобрать жалобу на ветки релиза"];

#[tokio::test]
async fn plan_tools_keep_directions_caps_and_edit_in_place() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    // Банальные шаги в план не идут.
    let err = format!("{:#}", tool(d, "plan_set", json!({ "steps": ["запустить cargo test", DIRS[1]] })).await.unwrap_err());
    assert!(err.contains("These are steps") && err.contains("TodoWrite"), "{err}");
    assert!(memory::trivial("прочитать src/board/mod.rs").is_some());
    assert!(memory::trivial("сделать коммит").is_some());
    assert!(memory::trivial("`cargo clippy` по всему проекту").is_some());
    assert!(memory::trivial(DIRS[0]).is_none());
    let r = tool(d, "plan_set", json!({ "goal": "Стабильная доска к релизу", "steps": [DIRS[0], DIRS[1], "Выполнить последовательно задачи #1 ○ #2 ○"] })).await.unwrap();
    // Ответ — изменение, строка плана и номера пунктов, без плана целиком.
    assert!(r.get("plan").is_none() && r["line"].as_str().unwrap().starts_with("План: 1/3"), "{r}");
    assert_eq!(r["items"].as_array().unwrap().len(), 3, "{r}");
    assert!(r["items"][0].as_str().unwrap().starts_with("[1]"), "{r}");
    let p = plan(&e);
    assert_eq!(p.steps.iter().map(|s| (s.id, s.status.as_str())).collect::<Vec<_>>(), vec![(1, "doing"), (2, "todo"), (3, "todo")]);
    // Новое — после текущего пункта.
    tool(d, "plan_insert", json!({ "text": DIRS[2], "reason": "просьба владельца" })).await.unwrap();
    assert_eq!(plan(&e).steps.iter().map(|s| s.id).collect::<Vec<_>>(), vec![1, 4, 2, 3]);
    assert!(tool(d, "plan_insert", json!({ "text": "прочитать README.md" })).await.is_err());
    // Предел куратора — 7 активных; правка пункта не считается новым.
    for t in ["Свести журналы панели в один отчёт", "Проверить ночную сборку на ноутбуке", "Обновить README про память куратора"] {
        tool(d, "plan_insert", json!({ "text": t, "after": "end" })).await.unwrap();
    }
    let err = format!("{:#}", tool(d, "plan_insert", json!({ "text": "Ещё одно большое направление работы" })).await.unwrap_err());
    assert!(err.contains("limit 7"), "{err}");
    tool(d, "plan_update", json!({ "id": 3, "text": "Выполнить последовательно задачи #1 ✓ #2 ● #3 ○" })).await.unwrap();
    assert!(plan(&e).steps.iter().any(|s| s.id == 3 && s.text.contains("#1 ✓ #2 ●")));
    // Сделан текущий — следующим становится первый «дальше».
    tool(d, "plan_step", json!({ "id": 1, "status": "done" })).await.unwrap();
    let p = plan(&e);
    assert_eq!(p.current().map(|s| s.id), Some(4));
    let block = p.block(&Agent::Curator);
    assert!(block.starts_with(PLAN_OPEN) && block.contains(CLASSIFY_RULE), "{block}");
    assert!(block.contains("Done: 1") && block.contains("[4] Разобрать жалобу") && block.contains("← now"), "{block}");
    assert!(!block.contains("● [1]"), "сделанное свёрнуто: {block}");
    assert!(block.lines().count() <= 40);
    // Сделанный пункт ушёл из плана и освободил место под новый.
    assert!(!p.steps.iter().any(|s| s.id == 1) && p.archive.iter().any(|s| s.id == 1));
    assert_eq!(p.line().as_deref().map(|l| l.starts_with("План: 2/7")), Some(true), "{:?}", p.line());
    tool(d, "plan_insert", json!({ "text": "Ещё одно большое направление работы", "after": "end" })).await.unwrap();
    // Вернуть сделанный в работу можно — он возвращается в план (если есть место).
    let err = format!("{:#}", tool(d, "plan_step", json!({ "id": 1, "status": "doing" })).await.unwrap_err());
    assert!(err.contains("limit 7"), "{err}");
    // Агенту задачи — предел 5.
    let t = engine::create_task(d, "mega", new_task("Агент")).await.unwrap();
    let agent = Caller { project: "mega".into(), role: Role::Task(t.id.clone()), chat: None };
    let five: Vec<String> = (1..=6).map(|i| format!("Направление работы агента номер {i}")).collect();
    assert!(mcp::call(d, &agent, "plan_set", &json!({ "steps": five })).await.is_err());
    mcp::call(d, &agent, "plan_set", &json!({ "steps": &five[..5] })).await.unwrap();
    // Прогресс задачи — по её плану.
    mcp::call(d, &agent, "plan_step", &json!({ "id": 1, "status": "done" })).await.unwrap();
    let p = engine::progress(d, "mega").remove(&t.id).unwrap();
    assert_eq!((p.source.as_str(), p.step.as_deref(), p.percent), ("plan", Some("1/5"), 20));
    // Записи: раздел по ключу, журнал — только панель.
    tool(d, "update_state", json!({ "section": "decisions", "content": "Сливаем через merge --no-ff" })).await.unwrap();
    assert!(tool(d, "update_state", json!({ "section": "journal", "content": "x" })).await.is_err());
    let st = tool(d, "get_state", json!({})).await.unwrap();
    assert!(st["state"].as_str().unwrap().contains("## Decisions and agreements\nСливаем через merge --no-ff"));
}

#[tokio::test]
async fn plan_block_every_turn_and_one_handoff_after_model_switch() {
    let e = env_conf("merge", 3, json!({ "models": ["cursor/gpt-5"] }), json!({}), json!({ "autoComplete": false }), json!({ "models": { "fallback": { "curator": ["opus", "cursor/gpt-5"] } } }));
    let d = &e.desk;
    let s0 = session::ensure_curator(d, "mega", None).await.unwrap();
    tool(d, "plan_set", json!({ "steps": [DIRS[0], DIRS[1]] })).await.unwrap();
    owner(&e, &s0.id, "как дела?").await;
    let first = last_sent(&e, &s0.id);
    assert_eq!(first.matches(HANDOFF_OPEN).count(), 1, "новый разговор — передача дел: {first}");
    assert!(first.contains(PLAN_OPEN) && first.contains("[1] Починить зависание") && first.ends_with("как дела?"), "{first}");
    // Каждый ход — план, передача дел — только раз.
    owner(&e, &s0.id, "и вот ещё").await;
    let second = last_sent(&e, &s0.id);
    assert!(second.starts_with(PLAN_OPEN) && !second.contains(HANDOFF_OPEN), "{second}");
    assert!(second.contains(CLASSIFY_RULE));
    // Лента показывает текст владельца: блоки сняты при чтении истории.
    assert_eq!(desk_claude::injected::strip(&second), "и вот ещё");
    // Переключение: Claude остановлен, сообщение владельца уходит уже на cursor/gpt-5 (перезапуск).
    let state = e.fake.session(&s0.id).unwrap();
    let t = crate::failover::stop_trigger(95, Some("2026-11-14T18:00:00Z"));
    let out = d.failover.switch(crate::failover_desk::DeskFailoverEnv::shared(d), &state, t, Some(msg("продолжи отчёт"))).await;
    let crate::failover::Outcome::Switched { id, restarted: true, sent: true, .. } = out else { panic!("{out:?}") };
    assert_ne!(id, s0.id);
    assert_eq!(e.fake.created.lock().unwrap().last().unwrap().resume.as_deref(), Some("sdk-s0"));
    let after = e.fake.sent_to(&id);
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(after[0].matches(HANDOFF_OPEN).count(), 1);
    assert!(after[0].contains("модель сменилась: opus → cursor/gpt-5") && after[0].contains("Owner's latest messages"), "{}", after[0]);
    assert!(after[0].contains("[1] Починить зависание") && after[0].ends_with("продолжи отчёт"), "{}", after[0]);
    owner(&e, &id, "спасибо").await;
    assert!(!last_sent(&e, &id).contains(HANDOFF_OPEN), "без дубля передачи дел");
}

#[tokio::test]
async fn compaction_event_and_owner_model_change_lead_to_handoff() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    let s0 = session::ensure_curator(d, "mega", None).await.unwrap();
    tool(d, "plan_set", json!({ "steps": [DIRS[0]] })).await.unwrap();
    owner(&e, &s0.id, "раз").await;
    settle().await;
    set_session(&e, &s0.id, |s| s.compactions = 1);
    e.fake.set_status(&s0.id, SessionStatus::Idle);
    settle().await;
    owner(&e, &s0.id, "два").await;
    let m = last_sent(&e, &s0.id);
    assert!(m.contains(HANDOFF_OPEN) && m.contains("контекст сжат") && m.contains("[1] Починить"), "{m}");
    memory::mark_session(d, &e.fake.session(&s0.id).unwrap(), "модель сменена владельцем: opus → cursor/gpt-5");
    owner(&e, &s0.id, "три").await;
    assert!(last_sent(&e, &s0.id).contains("модель сменена владельцем"));
}

/// Поддельный CLIProxy: отвечает `answer`, запоминает тела запросов.
pub(crate) async fn fake_proxy(answer: &'static str) -> (String, Arc<Mutex<Vec<Value>>>) {
    use axum::{routing::post, Json, Router};
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(vec![]));
    let s2 = seen.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let seen = s2.clone();
            async move {
                seen.lock().unwrap().push(body);
                Json(json!({ "choices": [{ "message": { "role": "assistant", "content": answer } }] }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, seen)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checkpoint_after_turns_without_updates() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false, "memory": { "checkpointTurns": 3, "summarizer": ["mini"] } }));
    let d = &e.desk;
    let (url, seen) = fake_proxy("## Цель и задачи владельца\nВыпустить 1.0 к пятнице\n\n## Следующий шаг\nСобрать сборку и проверить на ноутбуке").await;
    std::fs::write(e._tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    *e.fake.snap.lock().unwrap() = vec![
        ChatItem::User { id: "u1".into(), ts: "t".into(), text: "сделай релиз 1.0 к пятнице".into(), with_context: false, attachments: None, queued: None },
        ChatItem::Assistant { id: "a1".into(), ts: "t".into(), text: "Беру: сначала сборка, потом проверка.".into(), streaming: false, parent_id: None },
    ];
    let s0 = session::ensure_curator(d, "mega", None).await.unwrap();
    let a = engine::create_task(d, "mega", new_task("Сборка")).await.unwrap();
    session::curator_note(d, "mega", &a.id, "заведена", false).await;
    settle().await;
    for i in 0..3 {
        e.fake.finish_turn(&s0.id, &format!("ход {i}"));
        settle().await;
    }
    let mut ok = false;
    for _ in 0..50 {
        if d.board.memory.get("mega", &Agent::Curator).state_updated_by.as_deref() == Some("checkpoint") {
            ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let m = d.board.memory.get("mega", &Agent::Curator);
    assert!(ok, "снимка нет: {m:?}");
    assert_eq!(m.turns_since_update, 0);
    let state = d.board.memory.state("mega", &Agent::Curator);
    assert!(state.contains("Выпустить 1.0 к пятнице") && state.contains("Собрать сборку"), "{state}");
    assert!(state.contains("## Board journal") && state.contains("заведена"), "журнал не потерян: {state}");
    // Тот же поддельный CLIProxy спрашивает и решатель (подсказка размера новой задачи) — ищем снимок.
    let body = seen.lock().unwrap().iter().find(|b| b.to_string().contains("Беру: сначала сборка")).cloned().expect("запрос снимка");
    assert_eq!(body["model"], "mini");
}

#[tokio::test]
async fn grouped_plan_item_follows_board_events() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    let s0 = session::ensure_curator(d, "mega", None).await.unwrap();
    let t1 = engine::create_task(d, "mega", new_task("Первая")).await.unwrap();
    let t2 = engine::create_task(d, "mega", new_task("Вторая")).await.unwrap();
    tool(d, "plan_set", json!({ "steps": ["Выполнить последовательно задачи #1 ○ #2 ○", DIRS[1]] })).await.unwrap();
    d.board.update_task("mega", &t1.id, |t| t.status = "done".into()).unwrap();
    session::curator_note(d, "mega", &t1.id, "в Done", false).await;
    assert!(plan(&e).steps[0].text.contains("#1 ✓ #2 ○"), "{:?}", plan(&e).steps[0]);
    assert!(e.fake.notices.lock().unwrap().iter().any(|(s, t)| *s == s0.id && t.contains("пункт 1 обновлён: #1 ✓ #2 ○")));
    d.board.update_task("mega", &t2.id, |t| {
        t.status = "running".into();
        t.session_id = Some("x".into());
    })
    .unwrap();
    session::curator_note(d, "mega", &t2.id, "ход закончен", false).await;
    assert!(plan(&e).steps[0].text.contains("#1 ✓ #2 ●"));
    d.board.update_task("mega", &t2.id, |t| t.status = "done".into()).unwrap();
    session::curator_note(d, "mega", &t2.id, "влита и в Done", false).await;
    let p = plan(&e);
    // Все задачи пункта готовы — пункт закрыт сам и убран из плана в «Сделано».
    assert!(p.archive.iter().any(|s| s.id == 1 && s.status == "done" && s.text.contains("#1 ✓ #2 ✓")), "{:?}", p.archive);
    assert_eq!(p.steps.iter().map(|s| (s.id, s.status.as_str())).collect::<Vec<_>>(), vec![(2, "doing")]);
    // Журнал доски — в записях куратора.
    let st = d.board.memory.state("mega", &Agent::Curator);
    assert!(st.contains("#1 «Первая»: в Done") && st.contains("#2 «Вторая»: влита и в Done"), "{st}");
}

/// Активный режим: будит по плану, вопрос блокирует только свой пункт, пауза, разрешение, пределы.
#[tokio::test]
async fn autopilot_wakes_on_open_items_and_respects_guards() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false, "curator": { "autoContinueSeconds": 3600, "autoPerHour": 3 } }));
    let d = &e.desk;
    let s0 = session::ensure_curator(d, "mega", None).await.unwrap();
    // Плана нет — работы нет: ждать без стопа, заметки «куратор встал» нет.
    assert!(matches!(autopilot::try_wake(d, "mega").await, Err(Block::Wait(r)) if r.contains("нет открытых")));
    assert!(!e.fake.notices.lock().unwrap().iter().any(|(_, t)| t.contains("куратор встал")));
    autopilot::owner_wrote(d, "mega");
    tool(d, "plan_set", json!({ "steps": DIRS })).await.unwrap();
    assert_eq!(autopilot::try_wake(d, "mega").await, Ok(true));
    let m = last_sent(&e, &s0.id);
    assert!(m.contains(PLAN_OPEN) && m.contains("Continue with the plan: current item [1]"), "{m}");
    // Вопрос владельцу по пункту 1 — пункт ждёт, работа идёт по пункту 2.
    tool(d, "plan_update", json!({ "id": 1, "status": "waiting", "waiting_for": "owner", "question": "Какую ветку брать?" })).await.unwrap();
    assert_eq!(autopilot::try_wake(d, "mega").await, Ok(true));
    let m = last_sent(&e, &s0.id);
    assert!(m.contains("current item [2]") && m.contains("waiting for owner: «Какую ветку брать?»"), "{m}");
    let view = super::routes::memory_json(d, "mega", None);
    assert_eq!(view["questions"][0]["item"], 1);
    // Ответ владельца в чате — в пункт 1, пункт снова открыт, в блоке «ответ получен».
    owner(&e, &s0.id, "бери main").await;
    let p = plan(&e);
    assert_eq!((p.steps[0].status.as_str(), p.steps[0].answer.as_deref()), ("todo", Some("бери main")));
    assert!(last_sent(&e, &s0.id).contains("answer received: «бери main»"));
    // Пауза, разрешение, недоступная модель — ждать (не стоп).
    autopilot::set_paused(d, "mega", true);
    assert_eq!(autopilot::try_wake(d, "mega").await, Err(Block::Wait("на паузе".into())));
    autopilot::set_paused(d, "mega", false);
    set_session(&e, &s0.id, |s| s.status = SessionStatus::Waiting);
    assert!(matches!(autopilot::try_wake(d, "mega").await, Err(Block::Wait(r)) if r.contains("разрешения")));
    set_session(&e, &s0.id, |s| {
        s.status = SessionStatus::Idle;
        s.model = Some("bothub/claude-sonnet-4.5".into());
    });
    assert!(matches!(autopilot::try_wake(d, "mega").await, Err(Block::Wait(r)) if r.contains("модель недоступна")));
    set_session(&e, &s0.id, |s| s.model = Some("opus".into()));
    // Все открытые ждут других — ждать.
    for id in [1, 2, 3] {
        tool(d, "plan_step", json!({ "id": id, "status": "waiting", "note": "ждём агента #1" })).await.unwrap();
    }
    let n = e.fake.sent_to(&s0.id).len();
    assert!(matches!(autopilot::try_wake(d, "mega").await, Err(Block::Wait(r)) if r.starts_with("ждёт:")));
    assert_eq!(e.fake.sent_to(&s0.id).len(), n);
    // Предел в час: 3 пробуждения, дальше стоп с одной заметкой.
    let stops_before = e.fake.notices.lock().unwrap().iter().filter(|(_, t)| t.contains("куратор встал")).count();
    for id in [1, 2, 3] {
        tool(d, "plan_step", json!({ "id": id, "status": "todo" })).await.unwrap();
    }
    autopilot::owner_wrote(d, "mega");
    for _ in 0..3 {
        assert_eq!(autopilot::try_wake(d, "mega").await, Ok(true));
    }
    assert!(matches!(autopilot::try_wake(d, "mega").await, Err(Block::Stop(r)) if r.contains("в час")));
    assert!(autopilot::try_wake(d, "mega").await.is_err());
    let stops = e.fake.notices.lock().unwrap().iter().filter(|(_, t)| t.contains("куратор встал")).count();
    assert_eq!(stops, stops_before + 1, "одно уведомление на стоп");
    // Сообщение владельца снимает стоп; два хода без продвижения — снова стоп.
    autopilot::owner_wrote(d, "mega");
    for _ in 0..3 {
        autopilot::on_turn_end(d, "mega", "думаю", 0, 0, true);
    }
    assert!(matches!(autopilot::try_wake(d, "mega").await, Err(Block::Stop(r)) if r.contains("без продвижения")));
}

#[tokio::test]
async fn owner_message_preempts_scheduled_wake() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false, "curator": { "autoContinueSeconds": 1 } }));
    let d = &e.desk;
    let s0 = session::ensure_curator(d, "mega", None).await.unwrap();
    tool(d, "plan_set", json!({ "steps": DIRS })).await.unwrap();
    // Ход кончился — через секунду пробуждение…
    autopilot::on_turn_end(d, "mega", "сделал шаг", 1, 0, false);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(last_sent(&e, &s0.id).contains("Continue with the plan"));
    // …но владелец написал раньше — пробуждения нет.
    autopilot::on_turn_end(d, "mega", "сделал ещё шаг", 1, 0, false);
    owner(&e, &s0.id, "стоп, сначала вот это").await;
    let n = e.fake.sent_to(&s0.id).len();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(e.fake.sent_to(&s0.id).len(), n, "{:?}", e.fake.sent_to(&s0.id));
}

pub(crate) fn topic_hook(text: &str) -> Option<bool> {
    Some(text.contains("НОВАЯ ТЕМА"))
}

#[tokio::test]
async fn compaction_at_threshold_and_rolling_sessions() {
    let _ = context::TOPIC_HOOK.set(topic_hook);
    let e = env_with("merge", 3);
    let d = &e.desk;
    let s0 = session::ensure_curator(d, "mega", None).await.unwrap();
    tool(d, "plan_set", json!({ "steps": [DIRS[0]] })).await.unwrap();
    // 120k из 200k у opus — больше 50 %: /compact между ходами, один раз на сжатие.
    set_session(&e, &s0.id, |s| s.context_tokens = Some(120_000));
    let st = e.fake.session(&s0.id).unwrap();
    assert!(context::on_turn_end(d, &Agent::Curator, &st).await);
    assert!(last_sent(&e, &s0.id).starts_with("/compact Keep verbatim: the agent's plan"));
    assert!(!context::on_turn_end(d, &Agent::Curator, &st).await);
    assert_eq!(context::usage(d, &st)["percent"], 60);
    // Не новая часть: ход идёт / тема та же / прежнее не записано.
    set_session(&e, &s0.id, |s| s.context_tokens = Some(40_000));
    set_session(&e, &s0.id, |s| s.status = SessionStatus::Running);
    assert!(context::roll_reason(d, "mega", &e.fake.session(&s0.id).unwrap(), "НОВАЯ ТЕМА: отчёт по продажам").await.is_none());
    set_session(&e, &s0.id, |s| s.status = SessionStatus::Idle);
    let st = e.fake.session(&s0.id).unwrap();
    assert!(context::roll_reason(d, "mega", &st, "про доску: что с сортировкой?").await.is_none());
    d.board.memory.update("mega", &Agent::Curator, |m| m.turns_since_update = 2);
    assert!(context::roll_reason(d, "mega", &st, "НОВАЯ ТЕМА: отчёт по продажам").await.is_none());
    d.board.memory.update("mega", &Agent::Curator, |m| m.turns_since_update = 0);
    assert_eq!(context::roll_reason(d, "mega", &st, "НОВАЯ ТЕМА: отчёт по продажам").await.as_deref(), Some("новая тема"));
    // План выполнен — перед сообщением владельца в тот же чат уходит /clear, новой сессии нет.
    tool(d, "plan_step", json!({ "id": 1, "status": "done" })).await.unwrap();
    // Но выполненный план сам по себе не повод: ответ на вопрос модели или продолжение — без очистки.
    let st = e.fake.session(&s0.id).unwrap();
    assert!(context::roll_reason(d, "mega", &st, "восстанови, посмотри, насколько это нужно").await.is_none());
    let created = e.fake.created.lock().unwrap().len();
    let to = owner(&e, &s0.id, "НОВАЯ ТЕМА: теперь займись отчётом по продажам").await;
    assert_eq!(to, s0.id, "чат один");
    assert_eq!(e.fake.created.lock().unwrap().len(), created, "новой сессии нет");
    // Очистка идёт в фоне, сообщение ждёт её в очереди сессии.
    for _ in 0..200 {
        if e.fake.sent_to(&s0.id).last().is_some_and(|t| t.ends_with("НОВАЯ ТЕМА: теперь займись отчётом по продажам")) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let sent = e.fake.sent_to(&s0.id);
    let clear_at = sent.iter().position(|t| t == "/clear").expect("/clear");
    assert_eq!(clear_at, sent.len() - 2, "сообщение владельца — после /clear: {sent:?}");
    assert!(sent.iter().any(|t| t == "/clear"), "{sent:?}");
    assert!(sent.last().unwrap().ends_with("НОВАЯ ТЕМА: теперь займись отчётом по продажам"), "{sent:?}");
    assert!(e.fake.notices.lock().unwrap().iter().any(|(s, t)| *s == s0.id && t.starts_with("Контекст очищен: план выполнен")));
    assert_eq!(d.board.memory.get("mega", &Agent::Curator).parts, vec!["sdk-s0".to_string()]);
    assert!(sent.last().unwrap().contains(HANDOFF_OPEN) && sent.last().unwrap().contains("контекст очищен"), "передача дел в сообщении после /clear: {sent:?}");
    // План не менялся — следующее сообщение владельца не вызывает новую очистку.
    let st = e.fake.session(&s0.id).unwrap();
    assert!(context::roll_reason(d, "mega", &st, "НОВАЯ ТЕМА: ещё один вопрос по отчёту").await.is_none());
    let n = e.fake.sent_to(&s0.id).iter().filter(|t| *t == "/clear").count();
    owner(&e, &s0.id, "НОВАЯ ТЕМА: ещё один вопрос по отчёту").await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(e.fake.sent_to(&s0.id).iter().filter(|t| *t == "/clear").count(), n, "повторной очистки нет");
    // Появился новый пункт и его закрыли — план снова выполнен, очистка допустима.
    tool(d, "plan_insert", json!({ "text": DIRS[1] })).await.unwrap();
    tool(d, "plan_step", json!({ "id": 2, "status": "done" })).await.unwrap();
    assert_eq!(context::roll_reason(d, "mega", &st, "НОВАЯ ТЕМА: дальше другое дело").await.as_deref(), Some("план выполнен"));
}

/// Окружение и настройки Claude Code для куратора: пределы вывода и сжатия (имена — Claude Code 2.1).
#[tokio::test]
async fn curator_launch_caps_tool_output_and_compaction() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    session::ensure_curator(d, "mega", Some("cursor/gpt-4o".into())).await.unwrap();
    let c = e.fake.created.lock().unwrap().last().cloned().unwrap();
    let env: std::collections::HashMap<String, String> = c.setup.env.iter().cloned().collect();
    assert_eq!(env.get("BASH_MAX_OUTPUT_LENGTH").map(String::as_str), Some("12000"));
    assert_eq!(env.get("MAX_MCP_OUTPUT_TOKENS").map(String::as_str), Some("10000"));
    assert_eq!(env.get("CLAUDE_AUTOCOMPACT_PCT_OVERRIDE").map(String::as_str), Some("70"));
    assert_eq!(env.get("CLAUDE_CODE_AUTO_COMPACT_WINDOW").map(String::as_str), Some("128000"));
    assert_eq!(c.setup.settings.as_deref(), Some(r#"{"bashOutputMaxChars":12000}"#));
    assert!(c.setup.append.contains("ТВОЙ ПЛАН") && c.setup.append.contains("Выполнить последовательно задачи #1 #2 #3 #5"));
    assert!(c.setup.append.contains("waiting_for"));
}

#[test]
fn derive_steps_takes_top_level_directions() {
    let text = "План работы:\n\n1. **Найти, где ход агента задачи заканчивается**\n   - прочитать session.rs\n2) Вывести план агента на страницу задачи:\n3. запустить cargo test\n4. Вывести план агента на страницу задачи\n- Не в счёт: другой уровень?\n```\n1. код в блоке не пункт плана\n```\nПРОГРЕСС: 20%";
    // Верхний уровень — нумерованный (отступ 0); маркер «-» тоже на нулевом отступе и идёт в план.
    let s = memory::derive_steps(text, 5);
    assert_eq!(s[0], "Найти, где ход агента задачи заканчивается");
    assert_eq!(s[1], "Вывести план агента на страницу задачи");
    assert!(!s.iter().any(|x| x.contains("cargo")), "команды — не направления: {s:?}");
    assert_eq!(s.iter().filter(|x| x.contains("страницу задачи")).count(), 1, "без повторов: {s:?}");
    assert!(!s.iter().any(|x| x.contains("в блоке")), "{s:?}");
    assert!(!s.iter().any(|x| x.contains("session.rs")), "вложенное — не пункт: {s:?}");
    let many: String = (1..=9).map(|i| format!("{i}. Направление работы номер {i} по задаче\n")).collect();
    assert_eq!(memory::derive_steps(&many, memory::TASK_CAP).len(), 5);
    assert!(memory::derive_steps("Просто текст без списка.", 5).is_empty());
}

#[tokio::test]
async fn planning_turn_without_plan_set_derives_plan() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    let mut ids = vec![];
    for name in ["сам", "список", "пусто"] {
        let t = engine::create_task(d, "mega", new_task(name)).await.unwrap();
        engine::move_task(d, "mega", &t.id, "move_to_planning", true).await.unwrap();
        settle().await;
        let sid = d.board.task("mega", &t.id).unwrap().session_id.unwrap();
        ids.push((t.id, sid));
    }
    let plan_of = |id: &str| d.board.memory.get("mega", &Agent::Task(id.to_string())).plan;
    // 1) Агент сам записал план — панель его не трогает.
    let me = Caller { project: "mega".into(), role: Role::Task(ids[0].0.clone()), chat: None };
    mcp::call(d, &me, "plan_set", &json!({ "steps": [DIRS[0], DIRS[1]] })).await.unwrap();
    e.fake.set_status(&ids[0].1, SessionStatus::Running);
    e.fake.finish_turn(&ids[0].1, "1. Сделать что-то совсем другое по задаче\n2. И ещё одно направление работы");
    // 2) Только нумерованный список в ответе — план из него.
    e.fake.set_status(&ids[1].1, SessionStatus::Running);
    e.fake.finish_turn(&ids[1].1, "План:\n1. Найти, где заканчивается ход агента\n2. запустить cargo test\n3. Показать план агента на странице задачи\nПРОГРЕСС: 20% — план готов");
    // 3) Ни списка, ни плана — плана нет, всё живо.
    e.fake.set_status(&ids[2].1, SessionStatus::Running);
    e.fake.finish_turn(&ids[2].1, "Изучил код, план простой: поправлю одну строку.");
    settle().await;

    let p = plan_of(&ids[0].0);
    assert_eq!(p.steps.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), &DIRS[..2]);
    assert_ne!(p.updated_by.as_deref(), Some("board"));

    let p = plan_of(&ids[1].0);
    assert_eq!(p.steps.iter().map(|s| (s.text.as_str(), s.status.as_str())).collect::<Vec<_>>(), [("Найти, где заканчивается ход агента", "doing"), ("Показать план агента на странице задачи", "todo")]);
    assert_eq!(p.updated_by.as_deref(), Some("board"));
    let t = d.board.task("mega", &ids[1].0).unwrap();
    assert!(t.history.iter().any(|h| h.kind == "plan" && h.text.contains("составила")), "{:?}", t.history);
    // Карточка доски — строка плана.
    let board = engine::board_json(d, "mega").await.unwrap();
    let card = board["tasks"].as_array().unwrap().iter().find(|x| x["id"] == ids[1].0.as_str()).unwrap().clone();
    assert_eq!(card["planLine"], "1/2 · Найти, где заканчивается ход агента");
    let empty = board["tasks"].as_array().unwrap().iter().find(|x| x["id"] == ids[2].0.as_str()).unwrap().clone();
    assert!(empty["planLine"].is_null());

    assert!(plan_of(&ids[2].0).is_empty());
    assert_eq!(d.board.task("mega", &ids[2].0).unwrap().phase_status.as_deref(), Some("ready"));
}

/// `n` строк «- fact i …» по ~50 символов.
fn facts(n: usize) -> String {
    (1..=n).map(|i| format!("- fact {i:02}: the build cache lives in target/cache-{i:02}")).collect::<Vec<_>>().join("\n")
}

async fn wait_for(mut ok: impl FnMut() -> bool) -> bool {
    for _ in 0..80 {
        if ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[test]
fn handoff_and_archive_keep_newest_lines() {
    let body = facts(40);
    let state = memory::render(&[("Important facts and paths".into(), body.clone())]);
    let h = memory::state_for_handoff(&state, true);
    // Свежие строки в передаче дел, старые — нет; строки целые.
    assert!(h.contains("fact 40") && !h.contains("fact 01:"), "{h}");
    assert!(h.contains("earlier lines omitted"), "{h}");
    let kept: Vec<&str> = h.lines().filter(|l| l.starts_with("- fact")).collect();
    assert!(kept.iter().all(|l| body.lines().any(|b| b == *l)), "обрезка посреди строки: {kept:?}");
    assert!(kept.iter().map(|l| l.chars().count() + 1).sum::<usize>() <= memory::SECTION_BUDGET + 1);
    // Архив: старые записи уходят целиком, свежая остаётся.
    let entries: Vec<String> = (1..=5).map(|i| format!("## 0{i}.12.2026 — сжатие\n{}", facts(6))).collect();
    let capped = memory::cap_archive(&entries.join("\n\n"), 900);
    assert!(capped.chars().count() <= 901 && capped.contains("## 05.12") && !capped.contains("## 01.12"), "{capped}");
    assert!(capped.trim_start().starts_with("## "), "запись целиком: {capped}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compaction_over_budget_and_after_awaited_task_done() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false, "memory": { "summarizer": ["mini"] } }));
    let d = &e.desk;
    let (url, seen) = fake_proxy("## Owner's goal and tasks\n- Ship 1.0\n\n## Waiting for\n\n## Important facts and paths\n- fact 40: the build cache lives in target/cache-40").await;
    std::fs::write(e._tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    let compactions = || seen.lock().unwrap().iter().filter(|b| b.to_string().contains("You compact")).cloned().collect::<Vec<Value>>();
    let t = engine::create_task(d, "mega", new_task("Сборка")).await.unwrap();
    let me = Caller { project: "mega".into(), role: Role::Task(t.id.clone()), chat: None };
    mcp::call(d, &me, "update_state", &json!({ "section": "facts", "content": "- worktree is clean" })).await.unwrap();
    // Раздел сборки (`ext::NOTES`, о хозяине) — если он есть.
    let notes = crate::ext::NOTES.map(|(key, _)| key);
    if let Some(key) = notes {
        tool(d, "update_state", json!({ "section": key, "content": "- Любит короткие ответы" })).await.unwrap();
    }
    tool(d, "update_state", json!({ "section": "goal", "content": "- Ship 1.0" })).await.unwrap();
    tool(d, "update_state", json!({ "section": "waiting", "content": format!("- #{} build to finish", t.number) })).await.unwrap();
    // Порог: раздел ровно в бюджет — сжатия нет, на строку больше — есть.
    let mut body = facts(19);
    while body.chars().count() < memory::SECTION_BUDGET {
        body.push('x');
    }
    assert!(!memory::over_budget(&memory::render(&[("Important facts and paths".into(), body.clone())])));
    assert!(memory::over_budget(&memory::render(&[("Important facts and paths".into(), format!("{body}y"))])));
    tool(d, "update_state", json!({ "section": "facts", "content": facts(20) })).await.unwrap();
    settle().await;
    assert!(compactions().is_empty(), "в бюджете — без сжатия");
    tool(d, "update_state", json!({ "section": "facts", "content": facts(20).replace("fact 01", "fact 21").replace("fact 02", "fact 40"), "mode": "append" })).await.unwrap();
    let cur = || d.board.memory.get("mega", &Agent::Curator);
    assert!(wait_for(|| cur().compacted_at.is_some()).await, "сжатия нет: {:?}", cur());
    let req = compactions().remove(0).to_string();
    // Модель видит записки целиком (и старые строки), но не раздел о хозяине и не журнал.
    assert!(req.contains("fact 01:") && req.contains(&format!("#{} «Сборка»", t.number)), "{req}");
    assert!(!req.contains("Любит короткие") && !req.contains("Board journal"), "{req}");
    let state = d.board.memory.state("mega", &Agent::Curator);
    assert!(notes.is_none() || state.contains("- Любит короткие ответы"), "раздел о хозяине на месте: {state}");
    assert!(state.contains("fact 40") && !state.contains("fact 03:"), "{state}");
    assert!(!memory::over_budget(&state));
    let arch = tool(d, "get_state", json!({ "section": "archive" })).await.unwrap()["archive"].as_str().unwrap().to_string();
    assert!(arch.contains("сжатие") && arch.contains("fact 03:") && arch.contains("build to finish"), "{arch}");
    // Ожидаемая задача ушла в Done: её записки — в архив, записки куратора, которые её ждали, сжимаются.
    tool(d, "update_state", json!({ "section": "waiting", "content": format!("- #{} build to finish", t.number) })).await.unwrap();
    engine::move_task(d, "mega", &t.id, "move_to_done", true).await.unwrap();
    assert!(wait_for(|| compactions().len() == 2).await, "сжатия после Done нет");
    let ta = Agent::Task(t.id.clone());
    assert!(!d.board.memory.has_state("mega", &ta));
    assert!(d.board.memory.archive("mega", &ta).contains("worktree is clean"));
    assert!(wait_for(|| !d.board.memory.state("mega", &Agent::Curator).contains("build to finish")).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compaction_without_model_clips_tail_by_lines() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false, "memory": { "summarizer": ["mini"] } }));
    let d = &e.desk;
    tool(d, "update_state", json!({ "section": "owner", "content": "- Любит короткие ответы" })).await.unwrap();
    tool(d, "update_state", json!({ "section": "facts", "content": facts(40) })).await.unwrap();
    let cur = || d.board.memory.get("mega", &Agent::Curator);
    assert!(wait_for(|| cur().checkpoint_error.is_some()).await, "{:?}", cur());
    let state = d.board.memory.state("mega", &Agent::Curator);
    let f = memory::parse(&state).into_iter().find(|(h, _)| h == "Important facts and paths").unwrap().1;
    assert!(f.chars().count() <= memory::SECTION_BUDGET && f.ends_with("cache-40") && f.starts_with("- fact"), "{f}");
    assert!(state.contains("- Любит короткие ответы"));
    let arch = d.board.memory.archive("mega", &Agent::Curator);
    assert!(arch.contains("сжатие без модели") && arch.contains("- fact 01: the build cache lives in target/cache-01"), "{arch}");
}

/// Владелец убрал последнее сообщение (правка, удаление): куратор перезапущен на обрезанном разговоре,
/// но убранного нет в «последних сообщениях владельца», а передачи дел за этот перезапуск нет.
#[tokio::test]
async fn rewind_restart_drops_owner_message_and_handoff() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    let s0 = session::ensure_curator(d, "mega", None).await.unwrap();
    owner(&e, &s0.id, "первое").await;
    owner(&e, &s0.id, "лишнее  сообщение").await;
    let st = session::restart_curator(d, "mega", "владелец убрал своё последнее сообщение").await.unwrap();
    memory::after_rewind(d, &st, "лишнее сообщение");
    let m = d.board.memory.get("mega", &Agent::Curator);
    assert_eq!(m.owner.iter().map(|o| o.text.as_str()).collect::<Vec<_>>(), ["первое"]);
    owner(&e, &st.id, "исправленное").await;
    let sent = last_sent(&e, &st.id);
    assert!(!sent.contains(HANDOFF_OPEN) && !sent.contains("лишнее"), "{sent}");
}

#[test]
fn curator_snapshots_skip_cursor_and_grok() {
    assert!(!memory::summarizer_ok("cursor/gpt-5") && !memory::summarizer_ok("cursor/grok-4") && !memory::summarizer_ok("grok-4-fast"));
    assert!(memory::summarizer_ok("claude-sonnet-5-5") && memory::summarizer_ok("bothub/gpt-5"));
}

#[test]
fn curator_sees_stale_goal_when_plan_is_done() {
    let done = memory::Step { id: 1, text: "Перевести файлы на S3".into(), status: "done".into(), ..Default::default() };
    let p = memory::Plan { goal: "Миграция на S3".into(), archive: vec![done], ..Default::default() };
    assert!(p.block(&Agent::Curator).contains("this goal is stale"));
    let open = memory::Step { id: 2, text: "Ещё".into(), status: "todo".into(), ..Default::default() };
    assert!(!memory::Plan { steps: vec![open], ..p.clone() }.block(&Agent::Curator).contains("stale"));
}
