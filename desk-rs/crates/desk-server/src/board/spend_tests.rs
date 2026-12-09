use super::*;
use crate::board::metrics::project_stats_of;
use crate::board::prices::{price_recs, Price};
use serde_json::json;

const M: u64 = 1_000_000;

fn price(model: &str, input: f64, output: f64, cache_read: f64, cache_write: f64) -> Price {
    Price { model: model.into(), input, output, cache_read, cache_write, ..Price::default() }
}

fn prices() -> CostSettings {
    CostSettings { prices: vec![price("m-a", 10.0, 50.0, 1.0, 12.5), price("m-b", 2.0, 10.0, 0.2, 2.5)], default_price: None, ..CostSettings::default() }
}

fn turn(t: i64, task: Option<&str>, phase: &str, model: &str, tok: [u64; 4]) -> Rec {
    let [input, output, cache_read, cache_write] = tok;
    Rec { t, ev: Ev::Turn(Turn { task: task.map(String::from), phase: phase.into(), model: model.into(), input, output, cache_read, cache_write, ..Turn::default() }) }
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}

/// 2026-12-09 12:00 UTC.
const NOW: i64 = 1_796_817_600_000;
const H: i64 = HOUR_MS;

fn sources() -> Vec<Source> {
    let p1 = Source {
        pid: "p1".into(),
        name: "Первый".into(),
        board: vec![
            // m-a: 0,1×10 + 0,01×50 + 1×1 + 0,2×12,5 = 5,0 $; экономия 1×(10−1) − 0,2×(12,5−10) = 8,5 $.
            turn(NOW - H, Some("t1"), "running", "m-a", [M / 10, M / 100, M, M / 5]),
            // m-b, куратор: 0,5×2 + 0,1×10 + 2×0,2 = 2,4 $; экономия 2×(2−0,2) = 3,6 $.
            turn(NOW - 48 * H, None, "curator", "m-b", [M / 2, M / 10, 2 * M, 0]),
            // 40 дней назад: 1×10 = 10 $, кэша нет.
            turn(NOW - 40 * DAY_MS, Some("t0"), "running", "m-a", [M, 0, 0, 0]),
            Rec { t: NOW - H, ev: Ev::Outcome { task: "t1".into(), outcome: "done".into() } },
        ],
        other: vec![],
    };
    let mut gpt = turn(NOW - 5 * DAY_MS, None, PHASE_CHAT, "gpt-x", [1500, 500, 0, 0]);
    if let Ev::Turn(t) = &mut gpt.ev {
        t.cost = Some(0.3); // оценка Claude Code: цены в таблице нет
    }
    let p2 = Source {
        pid: "p2".into(),
        name: "Второй".into(),
        board: vec![],
        other: vec![
            // m-b, чат: 1×2 + 1×2,5 = 4,5 $; запись в кэш не окупилась: −1×(2,5−2) = −0,5 $.
            turn(NOW - 3 * H, None, PHASE_CHAT, "m-b", [M, 0, 0, M]),
            // Служебный вызов модели без цены: 1000 токенов не в итоге и не в экономии.
            turn(NOW - 30 * H, None, "service/brief", "x-unknown", [800, 200, 0, 0]),
            gpt,
        ],
    };
    vec![p1, p2]
}

#[test]
fn totals_savings_parts_models_and_series_by_hand() {
    let s = spend_of(&sources(), &prices(), 7, NOW, FixedOffset::east_opt(0).unwrap());
    // Итог: 5,0 + 2,4 + 4,5 + 0,3 = 12,2 $; экономия 8,5 + 3,6 − 0,5 = 11,6 $; без кэша 13,5 + 6,0 + 4,0 = 23,5 $.
    close(s.total.cost, 12.2);
    close(s.total.saving, 11.6);
    close(s.total.no_cache, 23.5);
    close(s.total.saving_share.unwrap(), 11.6 / 23.5);
    assert_eq!(s.total.turns, 5);
    assert_eq!((s.total.unpriced_turns, s.total.unpriced_tokens), (1, 1000));
    assert_eq!((s.total.unsaved_turns, s.total.unsaved_tokens), (2, 3000));

    // Проекты по убыванию трат, внутри — задачи, куратор, чаты, служебные.
    let names: Vec<&str> = s.projects.iter().map(|p| p.pid.as_str()).collect();
    assert_eq!(names, ["p1", "p2"]);
    close(s.projects[0].money.cost, 7.4);
    close(s.projects[0].money.saving, 12.1);
    let parts = |i: usize| s.projects[i].parts.iter().map(|p| (p.key.as_str(), p.money.cost)).collect::<Vec<_>>();
    assert_eq!(parts(0), [(PART_TASKS, 5.0), (PART_CURATOR, 2.4)]);
    let p2 = parts(1);
    assert_eq!(p2.iter().map(|p| p.0).collect::<Vec<_>>(), [PHASE_CHAT, PHASE_SERVICE]);
    close(p2[0].1, 4.8);
    close(p2[1].1, 0.0);
    assert_eq!(s.projects[1].parts[1].label, "Служебные вызовы");
    assert_eq!(s.projects[1].parts[1].money.unpriced_tokens, 1000);

    // Модели: m-b 2,4 + 4,5 = 6,9 $ (экономия 3,1), m-a 5,0 (8,5), gpt-x 0,3, x-unknown без цены.
    let models: Vec<(&str, f64, f64)> = s.models.iter().map(|m| (m.model.as_str(), m.money.cost, m.money.saving)).collect();
    assert_eq!(models.iter().map(|m| m.0).collect::<Vec<_>>(), ["m-b", "m-a", "gpt-x", "x-unknown"]);
    close(models[0].1, 6.9);
    close(models[0].2, 3.1);
    close(models[1].2, 8.5);

    // По дням: с 02.12 (начало окна) по 09.12 — 8 отрезков; 09.12 — задача и чат, 07.12 — куратор.
    assert!(!s.hourly);
    assert_eq!(s.series.len(), 8);
    assert_eq!(s.series[0].label, "02.12");
    let day = |label: &str| s.series.iter().find(|b| b.label == label).unwrap();
    close(day("09.12").cost, 9.5);
    close(day("09.12").saving, 8.0);
    close(day("09.12").by_project["p1"], 5.0);
    close(day("09.12").by_project["p2"], 4.5);
    close(day("09.12").by_model["m-a"], 5.0);
    close(day("09.12").by_model["m-b"], 4.5);
    close(day("07.12").cost, 2.4);
    close(day("04.12").by_model["gpt-x"], 0.3);
    close(s.series.iter().map(|b| b.cost).sum::<f64>(), s.total.cost);
    assert_eq!(s.other_since, Some(NOW - 5 * DAY_MS));
}

#[test]
fn periods_and_hourly_series() {
    let tz = FixedOffset::east_opt(3 * 3600).unwrap();
    // Всё время: и ход 40-дневной давности (10 $).
    let all = spend_of(&sources(), &prices(), 0, NOW, tz);
    close(all.total.cost, 22.2);
    close(all.total.no_cache, 33.5);
    assert_eq!(all.days, 0);
    assert_eq!(all.series.len(), 41);
    // 24 ч: задача, чат и служебный вызов — нет (30 ч назад); по часам, местное время UTC+3.
    let day = spend_of(&sources(), &prices(), 1, NOW, tz);
    close(day.total.cost, 9.5);
    assert!(day.hourly);
    assert_eq!(day.series.len(), 25);
    assert_eq!(day.series[0].label, "15:00");
    let hour = day.series.iter().find(|b| b.label == "14:00" && b.start > NOW - 2 * H).unwrap();
    close(hour.cost, 5.0);
}

#[test]
fn project_total_matches_board_statistics_windows() {
    let src = sources();
    let mut recs = src[0].board.clone();
    price_recs(&prices(), &mut recs);
    let board = project_stats_of(&recs, 30, NOW);
    for (i, days) in [1, 7, 30].into_iter().enumerate() {
        let s = spend_of(&src, &prices(), days, NOW, FixedOffset::east_opt(0).unwrap());
        let p1 = s.projects.iter().find(|p| p.pid == "p1").map_or(0.0, |p| p.money.cost);
        close(p1, board.windows[i].tokens.cost);
    }
}

#[test]
fn service_usage_from_chat_completions_and_anthropic() {
    let u = json!({ "prompt_tokens": 1200, "completion_tokens": 50, "prompt_tokens_details": { "cached_tokens": 1000 } });
    let t = crate::model_router::usage_turn("m-a", &u, "service/qa", 7).unwrap();
    assert_eq!((t.input, t.output, t.cache_read, t.cache_write, t.phase.as_str(), t.cost), (200, 50, 1000, 0, "service/qa", None));
    let u = json!({ "input_tokens": 10, "output_tokens": 5, "cache_read_input_tokens": 300, "cache_creation_input_tokens": 40 });
    let t = crate::model_router::usage_turn("m-a", &u, "service/x", 0).unwrap();
    assert_eq!((t.input, t.output, t.cache_read, t.cache_write), (10, 5, 300, 40));
    assert!(crate::model_router::usage_turn("m-a", &json!({ "prompt_tokens": 0 }), "service", 0).is_none());
}

#[test]
fn other_journal_is_separate_from_board_journal() {
    let tmp = tempfile::tempdir().unwrap();
    let m = crate::board::metrics::Metrics::new(tmp.path());
    m.record_other("p", Turn { phase: PHASE_CHAT.into(), model: "m-a".into(), input: 5, ..Turn::default() });
    assert!(tmp.path().join("metrics/other/p.jsonl").exists());
    assert!(!tmp.path().join("metrics/p.jsonl").exists());
    assert_eq!(m.snapshot("p").len(), 0);
    assert_eq!(m.snapshot_other("p").len(), 1);
    assert_eq!(m.journals(), (vec![], vec!["p".to_string()]));
}
