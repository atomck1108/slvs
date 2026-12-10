//! Цены моделей, настоящая стоимость BotHub, пересчёт истории, бюджет задачи (заметки → пауза →
//! карточка владельцу → продолжить/остановить), предел куратора, кэш промптов, отчёт за сутки,
//! неизменность системного промпта между ходами и перезапусками.

use serde_json::json;

use super::*;
use crate::approvals::ApprovalKind;
use crate::board::metrics::{self, Ev, Rec, Turn};
use crate::board::prices::{self, CostSettings, Match, Price};
use crate::board::store::{BoardFile, HistoryEntry};
use crate::board::tests::{env_board, new_task, settle, Env};
use crate::board::{digest, engine, mcp, session, Caller, Role};

fn turn(task: &str, model: &str, input: u64, output: u64, read: u64, write: u64) -> Turn {
    Turn { task: Some(task.into()), phase: "running".into(), model: model.into(), input, output, cache_read: read, cache_write: write, session: Some(format!("s-{task}")), ..Turn::default() }
}

// ---------- цены ----------

#[test]
fn price_table_resolves_exact_family_default_and_none() {
    let mut s = CostSettings::default();
    let (p, m) = s.resolve("claude-opus-4-7[1m]").unwrap();
    assert_eq!((p.model.as_str(), m, p.input, p.output), ("claude-opus-4-7", Match::Exact, 5.0, 25.0));
    // Маршрут, точки и дата снимка не мешают.
    assert_eq!(s.resolve("bothub/claude-haiku-4.5-20251001").unwrap().0.model, "claude-haiku-4-5");
    assert_eq!(s.resolve("claude-sonnet-5-5").unwrap().0.cache_read, 0.10);
    // Неизвестная версия и названия BotHub — по семейству.
    let (p, m) = s.resolve("anthropic/claude-4.9-sonnet").unwrap();
    assert_eq!((p.model.as_str(), m), ("*sonnet*", Match::Family));
    assert_eq!(s.resolve("opus").unwrap().0.model, "*opus*");
    // Чужая модель: без цены, пока нет цены по умолчанию.
    assert!(s.resolve("cursor/gpt-5").is_none());
    s.default_price = Some(Price { input: 1.0, output: 2.0, ..Price::default() });
    let (p, m) = s.resolve("cursor/gpt-5").unwrap();
    assert_eq!((m, p.output), (Match::Default, 2.0));
    // Своя цена владельца точнее семейства; узкий шаблон главнее широкого.
    s.prices.push(Price { model: "gpt-5*".into(), input: 1.25, output: 10.0, source: prices::SRC_OWNER.into(), ..Price::default() });
    s.prices.push(Price { model: "gpt-5-mini*".into(), input: 0.25, output: 2.0, ..Price::default() });
    assert_eq!(s.resolve("cursor/gpt-5-mini").unwrap().0.input, 0.25);
    assert_eq!(s.resolve("gpt-5-codex").unwrap().0.input, 1.25);
    // Стоимость: вход, выход, чтение и запись кэша.
    let t = turn("a", "claude-opus-4-7", 1_000_000, 100_000, 2_000_000, 400_000);
    let c = s.resolve(&t.model).unwrap().0.cost(&t);
    assert!((c - (5.0 + 2.5 + 1.0 + 2.5)).abs() < 1e-9, "{c}");
    assert!(prices::glob("*fable*", "claude-fable-5-2") && !prices::glob("claude-*", "gpt-5") && prices::glob("*-mini", "o4-mini"));
}

#[test]
fn settings_validate_and_survive_save() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = CostSettings { usd_rub: Some(92.5), ..CostSettings::default() };
    s.prices.push(Price { model: "  my-model ".into(), input: 1.0, ..Price::default() });
    s.digest.time = "7:5".into();
    let s = s.validated().unwrap();
    assert_eq!(s.prices.last().unwrap().model, "my-model");
    assert_eq!(s.prices.last().unwrap().source, prices::SRC_OWNER, "цена без пометки — владельца");
    assert_eq!(s.digest.time, "07:05");
    s.save(tmp.path()).unwrap();
    assert_eq!(CostSettings::load(tmp.path()), s);
    let bad = CostSettings { prices: vec![Price { model: "x".into(), input: -1.0, ..Price::default() }], ..CostSettings::default() };
    assert!(bad.validated().is_err());
}

#[test]
fn real_bothub_cost_beats_estimate() {
    let s = CostSettings::default();
    let mut t = turn("a", "bothub/claude-sonnet-4-6", 1_000_000, 0, 0, 0);
    s.price_turn(&mut t);
    assert_eq!((t.cost, t.exact), (Some(3.0), false), "оценка по таблице");
    t.real_cost = Some(0.42);
    s.price_turn(&mut t);
    assert_eq!((t.cost, t.exact), (Some(0.42), true), "настоящая стоимость BotHub");
    // Запросы прослойки этой сессии за время хода.
    let rec = |ts: &str, session: &str, cost: Option<f64>| crate::bothub_usage::UsageRecord { ts: ts.into(), session: Some(session.into()), cost, ..Default::default() };
    let records = vec![
        rec("2026-11-17T10:00:05Z", "s1", Some(0.1)),
        rec("2026-11-17T10:00:20Z", "s1", Some(0.25)),
        rec("2026-11-17T10:00:21Z", "s2", Some(9.0)),
        rec("2026-11-17T09:00:00Z", "s1", Some(5.0)),
        rec("2026-11-17T10:00:22Z", "s1", None),
    ];
    let from = crate::bothub_usage::parse_ts("2026-11-17T10:00:00Z").unwrap().timestamp_millis();
    let to = from + 60_000;
    assert!((metrics::bothub_cost(&records, "s1", from, to).unwrap() - 0.35).abs() < 1e-9);
    assert_eq!(metrics::bothub_cost(&records, "s3", from, to), None);
    // В сводке: точно + оценка.
    let mut est = turn("a", "claude-sonnet-4-6", 1_000_000, 0, 0, 0);
    est.session = None;
    let mut recs = vec![Rec { t: 1, ev: Ev::Turn(t.clone()) }, Rec { t: 2, ev: Ev::Turn(est) }];
    prices::price_recs(&s, &mut recs);
    let f = metrics::fold(&recs, 0, 10);
    let tok = &f.tasks["a"].tokens;
    assert!((tok.cost - 3.42).abs() < 1e-9 && (tok.exact - 0.42).abs() < 1e-9 && tok.exact_turns == 1, "{tok:?}");
}

#[test]
fn price_change_recomputes_history_but_keeps_real_cost() {
    let tmp = tempfile::tempdir().unwrap();
    let m = metrics::Metrics::new(tmp.path());
    m.record("p", Ev::Turn(turn("a", "claude-opus-4-7", 1_000_000, 0, 0, 0)));
    let mut real = turn("a", "bothub/gpt-5", 1_000_000, 0, 0, 0);
    real.real_cost = Some(0.5);
    m.record("p", Ev::Turn(real));
    m.record("p", Ev::Turn(turn("a", "cursor/gpt-5", 1_000_000, 0, 0, 0)));
    let s = m.task_stats("p", "a");
    assert!((s.tokens.cost - 5.5).abs() < 1e-9 && s.tokens.unpriced == 1, "{:?}", s.tokens);
    // Владелец меняет цену Opus и добавляет цену по умолчанию — история пересчитана, BotHub как был.
    let mut c = m.cost();
    c.prices.iter_mut().find(|p| p.model == "claude-opus-4-7").unwrap().input = 2.0;
    c.default_price = Some(Price { input: 1.0, ..Price::default() });
    m.set_cost(c);
    let s = m.task_stats("p", "a");
    assert!((s.tokens.cost - (2.0 + 0.5 + 1.0)).abs() < 1e-9 && s.tokens.unpriced == 0, "{:?}", s.tokens);
    assert!((m.task_spent("p", "a") - 3.5).abs() < 1e-9);
    // В журнале на диске — токены и настоящая стоимость, не пересчитанная цена.
    let text = std::fs::read_to_string(tmp.path().join("metrics").join("p.jsonl")).unwrap();
    assert!(text.contains("\"realCost\":0.5") && !text.contains("\"exact\""), "{text}");
}

// ---------- кэш промптов ----------

#[test]
fn cache_ratio_and_low_session() {
    let cfg = prices::CacheCfg::default();
    assert_eq!(metrics::cache_ratio(0, 0, 0), None);
    assert_eq!(metrics::cache_ratio(100, 300, 100), Some(0.6));
    // 4 хода — рано; 5 плохих — предупреждение; хорошие последние ходы — снято.
    let bad = vec![(9000, 500, 500); 4];
    assert!(!metrics::session_cache("s", &bad, &cfg).low);
    let bad5 = vec![(9000, 500, 500); 5];
    let c = metrics::session_cache("s", &bad5, &cfg);
    assert!(c.low && (c.recent.unwrap() - 0.05).abs() < 1e-9, "{c:?}");
    let mut mixed = vec![(9000, 500, 500); 5];
    mixed.extend(vec![(100, 9000, 100); 10]);
    assert!(!metrics::session_cache("s", &mixed, &cfg).low, "окно — последние 10 ходов");
}

// ---------- бюджет ----------

fn env_budget(budget: serde_json::Value) -> Env {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false }));
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("projects.json"), json!({ "version": 1, "projects": [{ "id": "mega", "name": "Mega", "budget": budget }] }).to_string()).unwrap();
    e
}

/// Ход задачи стоимостью `cost` (настоящей — чтобы не зависеть от цен) и проверка бюджета после него.
fn spend(e: &Env, id: &str, cost: f64) {
    let sid = e.desk.board.task("mega", id).unwrap().session_id.unwrap_or_else(|| format!("s-{id}"));
    let mut t = turn(id, "claude-opus-4-7", 1000, 100, 50_000, 0);
    t.session = Some(sid.clone());
    t.real_cost = Some(cost);
    e.desk.board.metrics.record("mega", Ev::Turn(t));
    after_turn(&e.desk, "mega", Some(id), &sid);
}

fn curator_saw(e: &Env, needle: &str) -> bool {
    e.fake.sent.lock().unwrap().iter().any(|(_, m)| m.contains(needle)) || e.desk.board.get("mega").curator.inbox.iter().any(|h| h.text.contains(needle))
}

#[test]
fn decide_thresholds() {
    let cfg = BudgetCfg::default();
    let none = Track::default();
    assert_eq!(decide(&cfg, 10.0, 7.9, &none), Step::None);
    assert_eq!(decide(&cfg, 10.0, 8.0, &none), Step::Warn { left: 2.0 });
    let warned = Track { warned_at: Some(10.0), ..Track::default() };
    assert_eq!(decide(&cfg, 10.0, 9.0, &warned), Step::None, "одно предупреждение на бюджет");
    assert_eq!(decide(&cfg, 10.0, 10.0, &warned), Step::Pause { raise: 5.0 });
    let paused = Track { paused_at: Some(10.0), ..warned.clone() };
    assert_eq!(decide(&cfg, 10.0, 12.0, &paused), Step::None, "пауза одна на бюджет");
    // Новый бюджет — новые пороги.
    assert_eq!(decide(&cfg, 15.0, 12.0, &paused), Step::Warn { left: 3.0 });
    let c = BudgetCfg::from_entry(&json!({ "budget": { "defaultTask": "2,5", "warnPct": 50, "pausePct": 90, "curatorMayRaiseBudget": false } }));
    assert_eq!((c.default_task, c.warn_pct, c.pause_pct, c.curator_raise_pct), (Some(2.5), 50.0, 90.0, 0.0));
    assert_eq!(BudgetCfg::from_entry(&json!({})), BudgetCfg::default());
    assert_eq!(size_in_report("План…\n**РАЗМЕР: m**"), Some("M".into()));
    assert_eq!(size_in_report("Size: L (большая)"), Some("L".into()));
    assert_eq!(size_in_report("нет оценки"), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn budget_warns_pauses_and_owner_continues_or_stops() {
    let e = env_budget(json!({ "defaultTask": 1.0 }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("бюджет")).await.unwrap();
    assert_eq!(t.budget, Some(1.0), "бюджет проекта по умолчанию");
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let sid = d.board.task("mega", &t.id).unwrap().session_id.unwrap();
    let plan = e.fake.sent_to(&sid).last().cloned().unwrap();
    assert!(plan.contains("РАЗМЕР: S"), "Planning просит оценку размера: {plan}");
    // Итог Planning с размером.
    on_planning_report(&d, "mega", &t.id, "План готов.\nРАЗМЕР: M");
    assert_eq!(d.board.task("mega", &t.id).unwrap().size.as_deref(), Some("M"));

    spend(&e, &t.id, 0.5);
    assert!(d.board.task("mega", &t.id).unwrap().budget_track.is_none_or(|tr| tr.warned_at.is_none()));
    // 80 %: заметка куратору и агенту (в сообщении следующей фазы).
    spend(&e, &t.id, 0.35);
    settle().await;
    let tt = d.board.task("mega", &t.id).unwrap();
    assert_eq!(tt.budget_track.as_ref().unwrap().warned_at, Some(1.0));
    assert!(curator_saw(&e, "осталось ~$0.15"), "куратору — заметка");
    e.fake.finish_turn(&sid, "план");
    settle().await;
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let run = e.fake.sent_to(&sid).last().cloned().unwrap();
    assert!(run.contains("осталось ~$0.15") && run.contains("сократи объём"), "агенту — в сообщении фазы: {run}");
    let again = e.desk.board.task("mega", &t.id).unwrap().budget_track.unwrap();
    assert!(again.agent_note.is_none(), "заметка агенту — один раз");

    // 100 %: между ходами — пауза, карточка владельцу.
    e.fake.finish_turn(&sid, "работа");
    settle().await;
    spend(&e, &t.id, 0.2);
    settle().await;
    let tt = d.board.task("mega", &t.id).unwrap();
    assert!(tt.frozen, "задача на паузе");
    let card = d.approvals.pending().into_iter().find(|a| a.kind == ApprovalKind::Budget).expect("карточка «Бюджет»");
    assert!(card.summary.contains(&format!("Задача #{} потратила бюджет $1.00", tt.number)) && card.summary.contains("продолжить (+$0.50)"), "{}", card.summary);
    assert!(card.title().contains("бюджет"));
    // Сессию не закрыли: пауза между ходами, ход не прерывался.
    assert!(session::alive(&d, Some(&sid)).is_some());
    // Следующий ход после паузы не ставит вторую паузу и не дублирует карточку.
    spend(&e, &t.id, 0.01);
    assert_eq!(d.approvals.pending().into_iter().filter(|a| a.kind == ApprovalKind::Budget).count(), 1);
    // Куратор разморозить не может.
    let cur = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    let err = mcp::call(&d, &cur, "freeze_task", &json!({ "task_id": t.id, "frozen": false })).await.unwrap_err();
    assert!(format!("{err}").contains("stopped by budget"), "{err}");

    // Владелец: продолжить (+$0.50) — бюджет $1.50, разморожена, карточка решена.
    let r = decide_card(&d, &card.id, true, "phone").await.unwrap();
    assert!(!r.already);
    let tt = d.board.task("mega", &t.id).unwrap();
    assert_eq!((tt.budget, tt.frozen), (Some(1.5), false));
    assert!(decide_card(&d, &card.id, true, "ui").await.unwrap().already, "второе нажатие — уже решено");
    // Снова до предела — новая карточка; «остановить» — задача остановлена.
    spend(&e, &t.id, 0.5);
    settle().await;
    let card2 = d.approvals.pending().into_iter().find(|a| a.kind == ApprovalKind::Budget).expect("вторая карточка");
    assert_ne!(card2.id, card.id);
    decide_card(&d, &card2.id, false, "ui").await.unwrap();
    let tt = d.board.task("mega", &t.id).unwrap();
    assert!(tt.frozen && tt.blocked_reason.as_deref() == Some("остановлена"), "{:?}", tt.blocked_reason);
    assert!(tt.history.iter().any(|h| h.kind == "budget" && h.text.contains("остановил")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curator_may_raise_budget_once_within_limit() {
    let cfg = BudgetCfg::default();
    assert!(curator_allows(&cfg, Some(2.0), None, 3.0).0);
    let (ok, why) = curator_allows(&cfg, Some(2.0), None, 3.5);
    assert!(!ok && why.contains("$3.00"), "{why}");
    let raised = Track { base: Some(2.0), curator_raises: 1, ..Track::default() };
    let (ok, why) = curator_allows(&cfg, Some(3.0), Some(&raised), 3.2);
    assert!(!ok && why.contains("только владелец"), "{why}");
    assert!(curator_allows(&cfg, Some(3.0), Some(&raised), 1.0).0, "снизить можно всегда");
    assert!(curator_allows(&cfg, None, None, 9.0).0, "задать бюджет задаче без него — можно");

    let e = env_budget(json!({ "curatorMayRaiseBudget": { "pct": 50, "times": 1 } }));
    let d = e.desk.clone();
    let cur = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    let v = mcp::call(&d, &cur, "create_task", &json!({ "title": "от куратора", "budget": 2, "size": "s" })).await.unwrap();
    let id = v["id"].as_str().unwrap().to_string();
    let t = d.board.task("mega", &id).unwrap();
    assert_eq!((t.budget, t.size.as_deref()), (Some(2.0), Some("S")));
    assert!(mcp::call(&d, &cur, "set_budget", &json!({ "task_id": id, "budget": 3.5 })).await.is_err(), "больше +50 %");
    mcp::call(&d, &cur, "set_budget", &json!({ "task_id": id, "budget": 3, "why": "тесты длиннее" })).await.unwrap();
    assert_eq!(d.board.task("mega", &id).unwrap().budget, Some(3.0));
    let err = mcp::call(&d, &cur, "set_budget", &json!({ "task_id": id, "budget": 3.1 })).await.unwrap_err();
    assert!(format!("{err}").contains("владелец"), "второй раз — только владелец: {err}");
    // Владелец задаёт сам — предел куратора считается заново.
    let tools = mcp::curator_tools();
    assert!(tools.iter().any(|t| t["name"] == "set_budget"));
    assert!(tools.iter().any(|t| t["name"] == "create_task" && t["inputSchema"]["properties"]["budget"].is_object()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn low_cache_logs_warning_once() {
    let e = env_budget(json!({}));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("кэш")).await.unwrap();
    for _ in 0..6 {
        let mut x = turn(&t.id, "claude-opus-4-7", 20_000, 100, 1000, 19_000);
        x.session = Some("sx".into());
        d.board.metrics.record("mega", Ev::Turn(x));
        after_turn(&d, "mega", Some(&t.id), "sx");
    }
    let h: Vec<HistoryEntry> = d.board.task("mega", &t.id).unwrap().history.into_iter().filter(|h| h.kind == "cache").collect();
    assert_eq!(h.len(), 1, "{h:?}");
    assert!(h[0].text.contains("кэш промптов почти не работает"));
    let s = d.board.metrics.task_stats("mega", &t.id);
    assert!(s.sessions.iter().any(|c| c.session == "sx" && c.low));
    let p = d.board.metrics.project_stats("mega", 1);
    assert_eq!(p.cache_warnings.len(), 1);
}

// ---------- отчёт за сутки ----------

#[test]
fn digest_from_synthetic_metrics() {
    let now: i64 = 1_800_000_000_000;
    let h = 3_600_000;
    let s = CostSettings::default();
    let ev = |t: i64, ev: Ev| Rec { t, ev };
    let meta = |id: &str, n: u64, title: &str| Ev::Meta { task: id.into(), number: n, title: title.into() };
    let state = |id: &str, phase: &str, ps: &str, wait: &str| Ev::State { task: id.into(), phase: phase.into(), ps: ps.into(), wait: wait.into() };
    let paid = |id: &str, model: &str, cost: f64| {
        let mut t = turn(id, model, 1000, 100, 100, 10);
        t.real_cost = Some(cost);
        Ev::Turn(t)
    };
    let mut recs = vec![
        // Вчера раньше суток: старая задача — не в отчёте.
        ev(now - 30 * h, meta("old", 1, "Старая")),
        ev(now - 30 * h, paid("old", "claude-opus-4-7", 9.0)),
        ev(now - 30 * h, Ev::Outcome { task: "old".into(), outcome: "done".into() }),
        // Готова: ждала владельца час.
        ev(now - 10 * h, meta("a", 2, "Кнопка")),
        ev(now - 10 * h, state("a", "running", "working", "work")),
        ev(now - 9 * h, state("a", "running", "blocked", "owner")),
        ev(now - 8 * h, state("a", "running", "working", "work")),
        ev(now - 7 * h, paid("a", "claude-opus-4-7", 2.0)),
        ev(now - 6 * h, state("a", "done", "", "idle")),
        ev(now - 6 * h, Ev::Outcome { task: "a".into(), outcome: "done".into() }),
        // Не вышла: возврат с причиной.
        ev(now - 5 * h, meta("b", 3, "Сломанное")),
        ev(now - 5 * h, paid("b", "bothub/gpt-5", 4.0)),
        ev(now - 4 * h, Ev::Ret { task: "b".into(), why: metrics::RET_CHECK.into(), note: "тесты красные".into() }),
        ev(now - 4 * h, Ev::Outcome { task: "b".into(), outcome: "failed".into() }),
        // Стоит по бюджету.
        ev(now - 3 * h, meta("c", 4, "Дорогая")),
        ev(now - 3 * h, paid("c", "claude-opus-4-7", 1.5)),
        // Куратор.
        ev(now - 2 * h, Ev::Wake { why: metrics::WAKE_OWNER.into() }),
        ev(now - 2 * h, Ev::Turn(Turn { phase: "curator".into(), model: "claude-opus-4-7".into(), real_cost: Some(0.5), ..Turn::default() })),
    ];
    // Сессия с плохим кэшем.
    for i in 0..5 {
        let mut t = turn("c", "claude-opus-4-7", 50_000, 10, 100, 1000);
        t.real_cost = Some(0.0);
        recs.push(ev(now - h + i, Ev::Turn(t)));
    }
    prices::price_recs(&s, &mut recs);
    let mut board = BoardFile::default();
    let mut c = crate::board::store::Task { id: "c".into(), number: 4, title: "Дорогая".into(), status: "running".into(), frozen: true, budget: Some(1.0), ..Default::default() };
    c.budget_track = Some(Track { paused_at: Some(1.0), card: Some("budget-x".into()), ..Track::default() });
    board.tasks.push(c);
    let p = digest::build_project("mega", "Mega", &recs, &board, &s, vec!["Mega: разрешить Bash? — git push (ждёт 12 мин)".into()], now);
    assert_eq!(p.done.iter().map(|i| i.number).collect::<Vec<_>>(), vec![2], "старая задача не попала");
    assert_eq!(p.failed.len(), 1);
    assert_eq!(p.failed[0].reason, "тесты красные");
    assert_eq!(p.stuck.len(), 1);
    assert!(p.stuck[0].reason.contains("бюджет"));
    assert_eq!(p.waited.len(), 1);
    assert_eq!((p.waited[0].number, p.waited[0].ms), (2, h as u64));
    assert!((p.spent - 8.0).abs() < 1e-9 && (p.curator - 0.5).abs() < 1e-9, "{} {}", p.spent, p.curator);
    assert_eq!(p.top.iter().map(|i| i.number).collect::<Vec<_>>(), vec![3, 2, 4], "дороже — выше");
    let by: Vec<(&str, f64)> = p.by_model.iter().map(|m| (m.model.as_str(), m.cost)).collect();
    assert_eq!(by, vec![("claude-opus-4-7", 4.0), ("bothub/gpt-5", 4.0)], "по моделям: Opus — задачи и куратор");
    assert_eq!(p.over_budget.len(), 1);
    assert_eq!(p.over_budget[0].budget, Some(1.0));
    assert_eq!(p.wakes.get("owner"), Some(&1));
    assert_eq!(p.cache.len(), 1);
    assert_eq!(p.pending.len(), 1);
    let short = digest::short(std::slice::from_ref(&p), p.spent, Some(100.0), crate::i18n::Lang::Ru);
    assert!(short.contains("$8.00 (≈800 ₽)") && short.contains("готово 1") && short.contains("не вышло 1") && short.contains("ждут вас 1") && short.contains("сверх бюджета 1"), "{short}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn digest_now_is_stored_and_carded() {
    let e = env_budget(json!({}));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("отчёт")).await.unwrap();
    let mut x = turn(&t.id, "claude-opus-4-7", 1000, 10, 0, 0);
    x.real_cost = Some(0.25);
    d.board.metrics.record("mega", Ev::Turn(x));
    let g = digest::deliver(&d, false).await.unwrap();
    assert!((g.spent - 0.25).abs() < 1e-9, "{g:?}");
    let hist = digest::history(&d.paths.data_dir);
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0].id, g.id);
    assert!(d.approvals.pending().iter().any(|a| a.kind == ApprovalKind::Report && a.url.contains(&g.id)));
    // Второй отчёт заменяет непрочитанный первый.
    let g2 = digest::deliver(&d, false).await.unwrap();
    let cards: Vec<_> = d.approvals.pending().into_iter().filter(|a| a.kind == ApprovalKind::Report).collect();
    assert_eq!(cards.len(), 1);
    assert!(cards[0].url.contains(&g2.id));
    assert_eq!(digest::history(&d.paths.data_dir)[0].id, g2.id, "новые первыми");
}

// ---------- системный промпт ----------

/// Системный промпт агента задачи не зависит от того, что меняется между ходами (этап, бюджет,
/// размер, история, итог фазы): после перезапуска сессии (`--resume`) он тот же байт в байт, и
/// кэш промптов продолженного разговора не сбивается.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn system_prompt_is_stable_across_turns_and_resume() {
    let e = env_budget(json!({ "defaultTask": 5 }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("промпт")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let first = e.fake.created.lock().unwrap().last().cloned().unwrap();
    let sid = d.board.task("mega", &t.id).unwrap().session_id.unwrap();
    // Между ходами меняется всё, что меняется на доске.
    e.fake.finish_turn(&sid, "план\nРАЗМЕР: L");
    settle().await;
    spend(&e, &t.id, 4.5);
    d.board
        .update_task("mega", &t.id, |t| {
            t.last_report = Some("другое".into());
            t.history.push(HistoryEntry { at: crate::board::store::now(), kind: "x".into(), text: "y".into() });
            t.updated_at = crate::board::store::now();
        })
        .unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    // Перезапуск сессии (как после смены модели или перезапуска панели): тот же системный промпт.
    d.claude().close_session(&sid).await;
    let ctx = engine::ctx(&d, "mega").unwrap();
    engine::ensure_task_session(&d, &ctx, &t.id).await.unwrap();
    let second = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(second.resume.is_some(), "продолженный разговор");
    assert_eq!(first.setup.append, second.setup.append, "системный промпт агента не меняется");
    assert_eq!(first.setup.mcp_configs, second.setup.mcp_configs, "набор MCP (и инструментов) тот же");
    assert!(!first.setup.append.contains("Бюджет") && !first.setup.append.contains("РАЗМЕР"), "бюджет и размер — в сообщениях фаз, не в промпте");

    // Куратор: заметки, план и события доски — в сообщениях; системный промпт тот же.
    let c1 = session::ensure_curator(&d, "mega", None).await.unwrap();
    let a1 = e.fake.created.lock().unwrap().last().cloned().unwrap().setup.append;
    session::curator_note(&d, "mega", &t.id, "что-то случилось", false).await;
    d.claude().close_session(&c1.id).await;
    session::ensure_curator(&d, "mega", None).await.unwrap();
    let a2 = e.fake.created.lock().unwrap().last().cloned().unwrap().setup.append;
    assert_eq!(a1, a2, "системный промпт куратора не меняется");
}

/// Ход независимого ревьюера ворот — траты задачи (этап `gate`), а `view` отдаёт разбивку по этапам.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reviewer_turn_counts_for_task_and_view_has_breakdown() {
    let e = env_budget(json!({}));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("ревью")).await.unwrap();
    spend(&e, &t.id, 0.5);
    d.board.update_task("mega", &t.id, |t| t.gate = Some(crate::board::gate_resume::GateState { stage: "review".into(), review_session: Some("rev-1".into()), ..Default::default() })).unwrap();
    let u = crate::claude_api::TurnTokens {
        session_id: "rev-1".into(),
        sdk_session_id: None,
        project_id: "mega".into(),
        model: Some("claude-sonnet-4-5".into()),
        result_id: "r".into(),
        input_tokens: 1000,
        output_tokens: 100,
        cache_read_tokens: 0,
        cache_creation_tokens: 0,
        cost_usd: 0.2,
        duration_ms: 1000,
        is_error: false,
    };
    metrics::on_turn(&d, &u);
    let s = d.board.metrics.task_stats("mega", &t.id);
    assert_eq!(s.tokens.turns, 2, "ход ревьюера — ход задачи");
    let gate = s.spend.iter().find(|p| p.phase == metrics::PHASE_GATE).expect("этап gate");
    assert_eq!((gate.model.as_str(), gate.tok.turns), ("claude-sonnet-4-5", 1));
    let v = view(&d, "mega", &d.board.task("mega", &t.id).unwrap());
    let rows = v["breakdown"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["phase"], "running", "дороже — выше");
    assert!((v["spent"].as_f64().unwrap() - rows.iter().map(|r| r["cost"].as_f64().unwrap()).sum::<f64>()).abs() < 1e-9);
    // Карточка доски: потрачено видно и без бюджета.
    let mut tv = json!({});
    annotate(&mut tv, &d.board.task("mega", &t.id).unwrap(), &spent_map(&d, "mega", &d.board.get("mega")));
    assert!(tv["spent"].as_f64().unwrap() > 0.5 && tv.get("budget").is_none());
}

/// Строка времени и денег: настоящие числа и выбор темпа (размер S или 80% бюджета/оценки — быстро).
#[test]
fn pace_line_numbers_and_tempo() {
    let p = Pace { elapsed_min: 125, spent: 3.1, budget: Some(8.0), estimate: Some((5.0, "средняя M-задачи (4 задач)".into())), size: Some("M".into()) };
    assert_eq!(
        p.text(),
        "Time and budget: 2 h 05 min on the task, spent $3.10 of the $8.00 budget (the panel pauses the task at the limit); estimate ~$5.00 (средняя M-задачи (4 задач)); size M. Pace: no rush — use the time and tools the work needs."
    );
    assert!(Pace { spent: 4.0, ..p.clone() }.quick(), "80% оценки");
    assert!(Pace { spent: 6.5, estimate: None, ..p.clone() }.quick(), "80% бюджета");
    assert!(Pace { size: Some("S".into()), ..p.clone() }.quick());
    assert!(!Pace { size: Some("L".into()), spent: 1.0, ..p.clone() }.quick());
    assert_eq!(Pace { elapsed_min: 7, ..Pace::default() }.text(), "Time and budget: 7 min on the task, spent $0.00. Pace: no rush — use the time and tools the work needs.");
}

/// Сообщение фазы и возврат в работу несут строку с расходом и бюджетом задачи.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn phase_and_resume_messages_show_time_and_budget() {
    let e = env_budget(json!({ "defaultTask": 4.0 }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", engine::NewTask { size: Some("S".into()), ..new_task("темп") }).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let sid = d.board.task("mega", &t.id).unwrap().session_id.unwrap();
    let first = e.fake.sent_to(&sid).last().cloned().unwrap();
    assert!(first.contains("Time and budget: 0 min on the task, spent $0.00 of the $4.00 budget") && first.contains("Pace: finish quickly"), "{first}");
    spend(&e, &t.id, 1.25);
    e.fake.finish_turn(&sid, "сделано");
    settle().await;
    engine::move_task(&d, "mega", &t.id, "resume", true).await.unwrap();
    settle().await;
    let resume = e.fake.sent_to(&sid).last().cloned().unwrap();
    assert!(resume.contains("spent $1.25 of the $4.00 budget"), "{resume}");
}
