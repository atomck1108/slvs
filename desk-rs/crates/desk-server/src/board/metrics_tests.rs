use super::*;
use crate::board::store::HistoryEntry;

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;

fn rec(t: i64, ev: Ev) -> Rec {
    Rec { t, ev }
}

fn state(task: &str, phase: &str, ps: &str, wait: &str) -> Ev {
    Ev::State { task: task.into(), phase: phase.into(), ps: ps.into(), wait: wait.into() }
}

fn turn(task: Option<&str>, phase: &str, model: &str, input: u64, output: u64, cost: Option<f64>, ms: u64) -> Ev {
    Ev::Turn(Turn { task: task.map(String::from), phase: phase.into(), model: model.into(), input, output, cache_read: 1000, cache_write: 10, cost, ms, error: false, ..Turn::default() })
}

/// Задача a: planning 10 мин, running 30 мин (из них 5 мин ждёт куратора по разрешению, 4 — владельца,
/// 3 — в ask_curator), ревью «не готово», снова running 10 мин, review 5 мин, слияние не прошло, Done.
fn synthetic() -> Vec<Rec> {
    let a = Some("a");
    vec![
        rec(T0, Ev::Meta { task: "a".into(), number: 7, title: "Кнопка".into() }),
        rec(T0, Ev::Kind { task: "a".into(), kind: "feature".into() }),
        rec(T0, state("a", "planning", "working", "work")),
        rec(T0 + 9 * MIN, turn(a, "planning", "opus", 100, 50, Some(0.5), 60_000)),
        rec(T0 + 10 * MIN, state("a", "running", "working", "work")),
        rec(T0 + 15 * MIN, state("a", "running", "blocked", "permitCurator")),
        rec(T0 + 20 * MIN, state("a", "running", "working", "work")),
        rec(T0 + 22 * MIN, state("a", "running", "blocked", "owner")),
        rec(T0 + 26 * MIN, state("a", "running", "working", "work")),
        rec(T0 + 30 * MIN, Ev::Wait { task: "a".into(), why: "curator".into(), ms: 3 * MIN as u64 }),
        rec(T0 + 39 * MIN, turn(a, "running", "opus", 200, 100, Some(1.0), 120_000)),
        rec(T0 + 40 * MIN, state("a", "review", "working", "work")),
        rec(T0 + 41 * MIN, turn(a, "review", "sonnet", 50, 20, Some(0.1), 30_000)),
        rec(T0 + 41 * MIN, Ev::Ret { task: "a".into(), why: RET_SELF_REVIEW.into(), note: "тесты".into() }),
        rec(T0 + 41 * MIN, state("a", "running", "working", "work")),
        rec(T0 + 51 * MIN, turn(a, "running", "opus", 10, 10, Some(0.2), 10_000)),
        rec(T0 + 51 * MIN, state("a", "review", "working", "work")),
        rec(T0 + 56 * MIN, Ev::Ret { task: "a".into(), why: RET_MERGE.into(), note: String::new() }),
        rec(T0 + 56 * MIN, state("a", "done", "", "idle")),
        rec(T0 + 56 * MIN, Ev::Outcome { task: "a".into(), outcome: "done".into() }),
        rec(T0 + 56 * MIN, Ev::Diff { task: "a".into(), add: 40, del: 3 }),
        // Задача b на модели не Claude: без цены, встала.
        rec(T0, Ev::Meta { task: "b".into(), number: 8, title: "Другое".into() }),
        rec(T0, state("b", "running", "working", "work")),
        rec(T0 + 5 * MIN, turn(Some("b"), "running", "cursor/gpt-5", 300, 30, None, 50_000)),
        rec(T0 + 5 * MIN, state("b", "running", "exited", "idle")),
        rec(T0 + 6 * MIN, Ev::Model { task: "b".into(), model: "sonnet".into(), failover: true }),
        rec(T0 + 8 * MIN, state("b", "running", "working", "work")),
        rec(T0 + 9 * MIN, turn(Some("b"), "running", "sonnet", 10, 10, Some(0.05), 5_000)),
        rec(T0 + 9 * MIN, state("b", "running", "ready", "idle")),
        rec(T0 + 9 * MIN, Ev::Outcome { task: "b".into(), outcome: "failed".into() }),
        // Куратор: пробуждения и ходы.
        rec(T0 + MIN, Ev::Wake { why: WAKE_OWNER.into() }),
        rec(T0 + 2 * MIN, turn(None, "curator", "opus", 400, 40, Some(0.3), 9_000)),
        rec(T0 + 3 * MIN, Ev::Wake { why: WAKE_AUTO.into() }),
        rec(T0 + 4 * MIN, turn(None, "curator", "opus", 100, 10, Some(0.1), 3_000)),
    ]
}

#[test]
fn folds_task_tokens_time_and_returns() {
    let now = T0 + 120 * MIN;
    let f = fold(&synthetic(), 0, now);
    let a = &f.tasks["a"];
    assert_eq!((a.number, a.title.as_str(), a.kind.as_deref()), (7, "Кнопка", Some("feature")));
    assert_eq!(a.outcome.as_deref(), Some("done"));
    assert_eq!(a.tokens.turns, 4);
    assert_eq!((a.tokens.input, a.tokens.output), (360, 180));
    assert!((a.tokens.cost - 1.8).abs() < 1e-9);
    assert_eq!(a.model.as_deref(), Some("opus"));
    // Этапы: planning 10, running 30 + 10, review 1 + 5 минут.
    assert_eq!(a.phase_ms["planning"], 10 * MIN as u64);
    assert_eq!(a.phase_ms["running"], 40 * MIN as u64);
    assert_eq!(a.phase_ms["review"], 6 * MIN as u64);
    // Ожидания: 5 мин куратора по разрешению, 4 — владельца, 3 в ask_curator (вычтены из работы).
    assert_eq!(a.time.permit_curator, 5 * MIN as u64);
    assert_eq!(a.time.owner, 4 * MIN as u64);
    assert_eq!(a.time.curator, 3 * MIN as u64);
    assert_eq!(a.time.work, (56 - 9 - 3) as u64 * MIN as u64);
    assert_eq!((a.returns.self_review, a.returns.merge, a.returns.total()), (1, 1, 2));
    assert_eq!((a.lines_added, a.lines_deleted), (40, 3));
    // По фазам и моделям: running на opus — два хода.
    let run = a.by_phase_model.iter().find(|p| p.phase == "running" && p.model == "opus").unwrap();
    assert_eq!(run.tok.turns, 2);
    assert_eq!(a.by_phase_model[0].phase, "planning");

    let b = &f.tasks["b"];
    assert_eq!((b.failovers, b.model_switches), (1, 1));
    // Сессия закрылась в 5-й минуте, на запасной заработала в 8-й: 3 минуты failover.
    assert_eq!(b.time.failover, 3 * MIN as u64);
    assert_eq!(b.tokens.unpriced, 1);

    // Куратор: ходы по поводам пробуждения.
    assert_eq!(f.curator.turns, 2);
    assert_eq!(f.curator_by_wake["owner"].input, 400);
    assert_eq!(f.curator_by_wake["auto"].input, 100);
    assert_eq!((f.wakes["owner"], f.wakes["auto"]), (1, 1));
}

#[test]
fn model_stats_success_and_averages() {
    let f = fold(&synthetic(), 0, T0 + 120 * MIN);
    let rows = model_stats_of(&f);
    let opus = rows.iter().find(|r| r.model == "opus" && r.kind.is_none()).unwrap();
    assert_eq!((opus.tasks, opus.finished, opus.done), (1, 1, 1));
    assert_eq!(opus.success_rate, Some(1.0));
    assert!((opus.avg_cost - 1.7).abs() < 1e-9);
    assert_eq!(opus.by_phase["running"].turns, 2);
    // Возврат слияния — после хода opus; «не готово» — после хода sonnet.
    assert_eq!(opus.returns, 1);
    let sonnet = rows.iter().find(|r| r.model == "sonnet" && r.kind.is_none()).unwrap();
    // sonnet: ревью задачи a (done) и запасная у b (failed).
    assert_eq!((sonnet.tasks, sonnet.done, sonnet.finished), (2, 1, 2));
    assert_eq!(sonnet.success_rate, Some(0.5));
    assert_eq!(sonnet.returns, 1);
    assert!(rows.iter().any(|r| r.model == "opus" && r.kind.as_deref() == Some("feature")));
    let gpt = rows.iter().find(|r| r.model == "cursor/gpt-5").unwrap();
    assert_eq!(gpt.success_rate, Some(0.0));
    assert_eq!(gpt.avg_cost, 0.0);
}

#[test]
fn windows_clip_by_time() {
    let mut recs = synthetic();
    // Старый ход 10 дней назад: в 30 днях, не в 7 и не в 24 ч.
    recs.push(rec(T0 - 10 * DAY_MS, turn(Some("old"), "running", "opus", 1, 1, Some(5.0), 1)));
    let p = project_stats_of(&recs, 7, T0 + 120 * MIN);
    assert_eq!(p.windows.iter().map(|w| w.days).collect::<Vec<_>>(), [1, 7, 30]);
    assert!((p.windows[2].tokens.cost - p.windows[1].tokens.cost - 5.0).abs() < 1e-9);
    assert_eq!(p.windows[0].tokens, p.windows[1].tokens);
    assert_eq!(p.windows[1].done, 1);
    assert!(p.curator_share > 0.0 && p.curator_share < 1.0);
    assert_eq!(p.slowest[0].phase, "running");
    assert_eq!(p.slowest[0].number, 7);
    assert!(p.models.iter().all(|m| m.kind.is_none()));
    // Окно с середины работы: состояние на начало окна берётся из события до него.
    let f = fold(&synthetic(), T0 + 45 * MIN, T0 + 120 * MIN);
    assert_eq!(f.tasks["a"].phase_ms["running"], 6 * MIN as u64);
    assert_eq!(f.tasks["a"].phase_ms["review"], 5 * MIN as u64);
}

fn task(id: &str, status: &str, ps: Option<&str>) -> Task {
    Task { id: id.into(), number: 1, title: "t".into(), status: status.into(), phase_status: ps.map(String::from), ..Task::default() }
}

#[test]
fn changes_from_board_writes() {
    let old = BoardFile { tasks: vec![task("a", "running", Some("working")), task("gone", "running", Some("working"))], ..BoardFile::default() };
    let mut new = old.clone();
    new.tasks.retain(|t| t.id != "gone");
    let a = &mut new.tasks[0];
    a.phase_status = Some("blocked".into());
    a.blocked_reason = Some("ждёт куратора: Bash".into());
    a.failover_model = Some("sonnet".into());
    a.history.push(HistoryEntry { at: String::new(), kind: "recover".into(), text: String::new() });
    let evs: Vec<Ev> = changes(&old, &new, T0).into_iter().map(|r| r.ev).collect();
    assert!(evs.contains(&state("a", "running", "blocked", "permitCurator")));
    assert!(evs.contains(&Ev::Model { task: "a".into(), model: "sonnet".into(), failover: true }));
    assert!(evs.contains(&Ev::Restart { task: "a".into(), recover: true }));
    assert!(evs.contains(&Ev::Outcome { task: "gone".into(), outcome: "cancelled".into() }));

    let mut done = new.clone();
    done.tasks[0].status = "done".into();
    done.tasks[0].history.push(HistoryEntry { at: String::new(), kind: "move".into(), text: "→ done".into() });
    let evs: Vec<Ev> = changes(&new, &done, T0).into_iter().map(|r| r.ev).collect();
    assert!(evs.contains(&Ev::Outcome { task: "a".into(), outcome: "done".into() }));
    assert!(!evs.iter().any(|e| matches!(e, Ev::Restart { .. })), "старая запись истории не повторяется");
    // Без изменений — без событий; новая задача в Backlog — только заголовок.
    assert!(changes(&done, &done, T0).is_empty());
    let mut fresh = done.clone();
    fresh.tasks.push(task("n", "backlog", None));
    let evs: Vec<Ev> = changes(&done, &fresh, T0).into_iter().map(|r| r.ev).collect();
    assert_eq!(evs, vec![Ev::Meta { task: "n".into(), number: 1, title: "t".into() }]);
}

#[test]
fn persists_across_reload_and_skips_bad_lines() {
    let dir = tempfile::tempdir().unwrap();
    let m = Metrics::new(dir.path());
    m.append("mega", synthetic());
    m.ret("mega", "a", RET_CHECK, "cargo test упал");
    let before = m.task_stats("mega", "a");
    assert_eq!(before.returns.check, 1);
    // Оборванная строка и неизвестное событие не ломают чтение.
    let file = dir.path().join("metrics/mega.jsonl");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("{\"t\":1,\"k\":\"future\",\"x\":1}\n{\"t\":2,\"k\":\"tur");
    std::fs::write(&file, text).unwrap();
    let again = Metrics::new(dir.path());
    let after = again.task_stats("mega", "a");
    assert_eq!(after.tokens, before.tokens);
    assert_eq!(after.returns, before.returns);
    assert_eq!(after.phase_ms, before.phase_ms);
    assert!(!again.model_stats("mega", 0).is_empty());
    assert!(again.project_stats("mega", 30).has_data);
}

#[test]
fn board_update_records_events() {
    let dir = tempfile::tempdir().unwrap();
    let board = crate::board::Board::new(dir.path());
    board.update("p", |b| b.tasks.push(task("a", "backlog", None))).unwrap();
    board.update_task("p", "a", |t| {
        t.status = "planning".into();
        t.phase_status = Some("working".into());
    })
    .unwrap();
    board.update_task("p", "a", |t| t.status = "done".into()).unwrap();
    let again = Metrics::new(dir.path());
    let s = again.task_stats("p", "a");
    assert_eq!(s.outcome.as_deref(), Some("done"));
    assert_eq!(s.number, 1);
    assert!(s.phase_ms.contains_key("planning"));
}

#[test]
fn numstat() {
    assert_eq!(parse_numstat("10\t2\ta.rs\n-\t-\tbin.png\n3\t0\tb.rs"), (13, 2));
    assert_eq!(parse_numstat(""), (0, 0));
}

/// Разбивка трат страницы задачи: ходы `running` после возврата — доработка, ход ревьюера ворот —
/// свой этап (в траты задачи, но не в статистику моделей); по убыванию стоимости.
#[test]
fn spend_breakdown_splits_rework_and_gate() {
    let a = Some("a");
    let recs = vec![
        rec(T0, state("a", "planning", "working", "work")),
        rec(T0 + MIN, turn(a, "planning", "opus", 100, 50, Some(0.5), 1000)),
        rec(T0 + 2 * MIN, state("a", "running", "working", "work")),
        rec(T0 + 3 * MIN, turn(a, "running", "opus", 100, 50, Some(1.0), 1000)),
        rec(T0 + 4 * MIN, turn(a, "running", "opus", 100, 50, Some(0.25), 1000)),
        rec(T0 + 5 * MIN, turn(a, PHASE_GATE, "sonnet", 100, 50, Some(0.3), 1000)),
        rec(T0 + 5 * MIN, Ev::Ret { task: "a".into(), why: RET_REVIEW.into(), note: String::new() }),
        rec(T0 + 6 * MIN, turn(a, "running", "opus", 100, 50, Some(0.4), 1000)),
        rec(T0 + 7 * MIN, turn(a, "running", "kimi", 100, 50, None, 1000)),
        rec(T0 + 8 * MIN, state("a", "review", "working", "work")),
        rec(T0 + 9 * MIN, turn(a, "review", "opus", 100, 50, Some(0.1), 1000)),
        // Ход куратора — не задачи.
        rec(T0 + 9 * MIN, turn(None, "curator", "opus", 100, 50, Some(9.0), 1000)),
    ];
    let s = task_stats_of(&recs, "a", &Default::default(), T0 + 10 * MIN);
    let rows: Vec<(&str, &str, u64, f64)> = s.spend.iter().map(|p| (p.phase.as_str(), p.model.as_str(), p.tok.turns, (p.tok.cost * 100.0).round() / 100.0)).collect();
    assert_eq!(
        rows,
        vec![("running", "opus", 2, 1.25), ("planning", "opus", 1, 0.5), (PHASE_REWORK, "opus", 1, 0.4), (PHASE_GATE, "sonnet", 1, 0.3), ("review", "opus", 1, 0.1), (PHASE_REWORK, "kimi", 1, 0.0)]
    );
    assert_eq!(s.spend.iter().find(|p| p.model == "kimi").unwrap().tok.unpriced, 1);
    // Всего у задачи — вместе с ревьюером, без куратора.
    assert!((s.tokens.cost - 2.55).abs() < 1e-9, "{}", s.tokens.cost);
    assert_eq!(s.spend.iter().map(|p| p.tok.turns).sum::<u64>(), s.tokens.turns);
    // Модель ревьюера не считается моделью задачи (маршрутизатор).
    assert!(!s.by_model.contains_key("sonnet"));
    // Карточки доски: та же сумма, копится по мере записи и пересчитывается при смене цен.
    use crate::board::prices::{CostSettings, Price};
    let dir = tempfile::tempdir().unwrap();
    let m = Metrics::new(dir.path());
    m.set_cost(CostSettings { prices: vec![], ..CostSettings::default() });
    m.append("mega", recs);
    let spent = m.spent_by_task("mega");
    assert!((spent["a"] - 2.55).abs() < 1e-9);
    assert_eq!(spent.len(), 1);
    m.set_cost(CostSettings { prices: vec![Price { model: "kimi".into(), input: 1000.0, ..Price::default() }], ..CostSettings::default() });
    assert!((m.spent_by_task("mega")["a"] - 2.65).abs() < 1e-9, "новые цены");
    m.append("mega", vec![rec(T0 + 11 * MIN, turn(a, "running", "kimi", 1000, 0, None, 1000))]);
    assert!((m.spent_by_task("mega")["a"] - 3.65).abs() < 1e-9, "новый ход досчитан");
    assert!((m.spent_by_task("mega")["a"] - m.task_spent("mega", "a")).abs() < 1e-9);
}
