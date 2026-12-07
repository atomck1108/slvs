//! Визуальные проверки: разница снимков, «до»/«после» с поддельным рендером (PNG из дерева),
//! кэш базы, картинки ревьюеру, возврат при неудачном рендере, настройки туда и обратно.

use std::path::{Path, PathBuf};

use image::{Rgba, RgbaImage};
use serde_json::{json, Value};

use super::*;
use crate::board::tests::{env_board, new_task, settle, Env};
use crate::board::{engine, Task};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = desk_claude::command::std_command("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn img(w: u32, h: u32, black_cols: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, _| if x < black_cols { Rgba([0, 0, 0, 255]) } else { Rgba([255, 255, 255, 255]) })
}

#[test]
fn diff_stats_and_heatmap() {
    let a = img(20, 10, 0);
    let (s, heat) = diff_images(&a, &a, TOLERANCE);
    assert_eq!((s.changed_pct, s.max_delta, s.size_changed), (0.0, 0, false));
    assert!(heat.pixels().all(|p| p[0] == p[1]), "без разницы — серая");
    let b = img(20, 10, 2);
    let (s, heat) = diff_images(&a, &b, TOLERANCE);
    assert_eq!((s.changed_pct, s.max_delta, s.mean_delta), (10.0, 255, 25.5));
    let red = heat.get_pixel(0, 0);
    assert!(red[0] > 200 && red[1] < 60, "изменившееся — красное: {red:?}");
    // Мелкий шум ниже допуска — не разница.
    let noisy = RgbaImage::from_fn(20, 10, |_, _| Rgba([250, 250, 250, 255]));
    assert_eq!(diff_images(&a, &noisy, TOLERANCE).0.changed_pct, 0.0);
    // Другой размер: лишнее — изменилось.
    let (s, heat) = diff_images(&a, &img(20, 20, 0), TOLERANCE);
    assert!(s.size_changed && s.changed_pct == 50.0 && heat.dimensions() == (20, 20), "{s:?}");
}

#[test]
fn config_and_suggestions() {
    let c = VisualConfig::from_value(&json!({ "checks": [{ "command": "make shots", "onlyIf": "web/**", "threshold": 2.5, "dir": "../x" }, { "name": "пусто" }], "failOnDiff": true }));
    assert_eq!(c.checks.len(), 1);
    assert_eq!((c.checks[0].name.as_str(), c.checks[0].threshold, c.checks[0].dir.as_str(), c.fail_on_diff), ("make shots", 2.5, "", true), "`..` в dir не пускается");
    assert_eq!(VisualConfig::from_value(&Value::Null), VisualConfig::default());

    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    std::fs::create_dir_all(r.join("game/tools")).unwrap();
    std::fs::write(r.join("game/project.godot"), "").unwrap();
    std::fs::write(r.join("game/tools/screenshot.tscn"), "").unwrap();
    std::fs::create_dir_all(r.join("web")).unwrap();
    std::fs::write(r.join("web/package.json"), r#"{"devDependencies":{"@playwright/test":"1"}}"#).unwrap();
    std::fs::write(r.join("web/yarn.lock"), "").unwrap();
    std::fs::create_dir_all(r.join("api")).unwrap();
    std::fs::write(r.join("api/package.json"), r#"{"dependencies":{"express":"4"}}"#).unwrap();
    let s = suggest(r);
    assert_eq!(s.len(), 2, "{s:?}");
    assert!(s[0].command.starts_with("cd game && ") && s[0].command.contains("res://tools/screenshot.tscn -- \"$VISUAL_OUT/menu.png\"") && s[0].only_if == "game/**", "{s:?}");
    assert_eq!(s[1].command, "cd web && yarn playwright test --grep @visual");
    // Godot без tools/screenshot.tscn — без подсказки.
    std::fs::remove_file(r.join("game/tools/screenshot.tscn")).unwrap();
    assert_eq!(suggest(r).len(), 1);
}

/// Поддельный рендер: копирует `shot.png` из дерева в `$VISUAL_OUT` и отмечает запуск в журнале.
fn fake_cmd(log: &Path) -> String {
    format!("echo run >> {}; cp shot.png \"$VISUAL_OUT/main.png\"", log.display())
}

fn env_v(quality: Value) -> Env {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": true, "autoMergeRetries": 1, "notifyDone": false }));
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("projects.json"), json!({ "version": 1, "projects": [{ "id": "mega", "name": "Mega", "quality": quality }] }).to_string()).unwrap();
    img(40, 20, 0).save(e.repo.join("shot.png")).unwrap();
    git(&e.repo, &["add", "."]);
    git(&e.repo, &["commit", "-q", "-m", "снимок"]);
    e
}

fn task(e: &Env, id: &str) -> Task {
    e.desk.board.task("mega", id).unwrap()
}

async fn wait_task(e: &Env, id: &str, ok: impl Fn(&Task) -> bool) -> Task {
    for _ in 0..200 {
        settle().await;
        let t = task(e, id);
        if ok(&t) {
            return t;
        }
    }
    let t = task(e, id);
    panic!("задача не дошла: {} {:?}\n{:#?}", t.status, t.phase_status, t.history.iter().rev().take(8).collect::<Vec<_>>());
}

/// Задача в Running, правит снимок (`shot.png` наполовину чёрный) и говорит «готово».
async fn task_with_shot(e: &Env, title: &str, black: u32) -> Task {
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task(title)).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let wt = PathBuf::from(task(e, &t.id).worktree.unwrap());
    img(40, 20, black).save(wt.join("shot.png")).unwrap();
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-q", "-m", "кнопка"]);
    let s = task(e, &t.id).session_id.unwrap();
    e.fake.finish_turn(&s, "сделал");
    wait_task(e, &t.id, |t| t.status == "review").await;
    e.fake.finish_turn(&s, "Проверено.\nИТОГ: готово");
    t
}

#[tokio::test]
async fn before_after_go_to_reviewer_and_task_page() {
    let tmp = tempfile::tempdir().unwrap();
    let log = tmp.path().join("runs.log");
    let e = env_v(json!({ "independentReview": { "mode": "big", "bigLines": 100000, "model": "rev-model" }, "visual": { "checks": [{ "name": "главный экран", "command": fake_cmd(&log), "onlyIf": "*.png", "threshold": 1 }] } }));
    let d = e.desk.clone();
    let t = task_with_shot(&e, "кнопка", 10).await;
    // Дифф маленький, но снимки изменились — ревью зовётся и в режиме «для крупных правок».
    let mut rev = None;
    for _ in 0..150 {
        settle().await;
        let created = e.fake.created.lock().unwrap().clone();
        if let Some(i) = created.iter().position(|c| c.title.starts_with("Ревью")) {
            let s = format!("s{i}");
            if let Some(m) = e.fake.messages.lock().unwrap().iter().find(|(x, _)| *x == s).map(|(_, m)| m.clone()) {
                rev = Some((s, m));
                break;
            }
        }
    }
    let (rs, msg) = rev.expect("сессия ревьюера");
    assert!(msg.prompt.contains("## UI screenshots") && msg.prompt.contains("главный экран / main.png: изменилось 25.00% пикселей (порог 1%)"), "{}", msg.prompt);
    assert_eq!(msg.images.len(), 3, "до, после, карта");
    assert!(msg.images.iter().all(|i| i.mime == "image/png" && !i.data.is_empty()));
    let run = load_run(&d, "mega", &t.id).expect("прогон на странице задачи");
    assert_eq!(run.status, "diff");
    let im = &run.checks[0].images[0];
    assert!(im.over && im.stats.changed_pct == 25.0 && im.before.is_some() && im.heat.is_some(), "{im:?}");
    for p in [im.before.as_ref().unwrap(), &im.after, im.heat.as_ref().unwrap()] {
        assert!(root(&d, "mega").join(p).is_file(), "{p}");
    }
    // «До» отрисовано во временном worktree базы: снимок белый, как в main, и worktree убран.
    let before = image::open(root(&d, "mega").join(im.before.as_ref().unwrap())).unwrap().to_rgba8();
    assert_eq!(before.get_pixel(0, 0)[0], 255);
    assert_eq!(git(&e.repo, &["worktree", "list"]).lines().count(), 2, "основное дерево и worktree задачи");
    assert!(task(&e, &t.id).history.iter().any(|h| h.kind == "visual" && h.text.contains("сверх порога 1")));
    e.fake.finish_turn(&rs, r#"{"ok": true, "problems": [], "severity": "none"}"#);
    wait_task(&e, &t.id, |t| t.status == "done").await;
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 2, "до и после — по разу");
}

#[tokio::test]
async fn base_render_cached_by_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let log = tmp.path().join("runs.log");
    let e = env_v(json!({}));
    let sha = git(&e.repo, &["rev-parse", "HEAD"]);
    let c = ShotCheck { name: "x".into(), command: fake_cmd(&log), only_if: vec![], dir: String::new(), threshold: 1.0, timeout: std::time::Duration::from_secs(30) };
    let a = base_shots(&e.desk, "mega", &e.repo, &sha, &c, &[]).await.unwrap();
    let b = base_shots(&e.desk, "mega", &e.repo, &sha, &c, &[]).await.unwrap();
    assert_eq!(a, b);
    assert!(a.join("main.png").is_file());
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1, "второй раз — из кэша");
    // Ошибка рендера базы тоже в кэше (не гонять сломанную базу на каждой задаче).
    let bad = ShotCheck { command: format!("echo run >> {}; exit 4", log.display()), ..c.clone() };
    assert!(base_shots(&e.desk, "mega", &e.repo, &sha, &bad, &[]).await.unwrap_err().contains("код 4"));
    assert!(base_shots(&e.desk, "mega", &e.repo, &sha, &bad, &[]).await.unwrap_err().contains("из кэша"));
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 2);
}

#[tokio::test]
async fn render_failure_returns_task_like_a_check() {
    let e = env_v(json!({ "visual": { "checks": [{ "name": "экран", "command": "test -f nothere.txt && cp shot.png \"$VISUAL_OUT/a.png\"" }] } }));
    let t = task_with_shot(&e, "сломанный рендер", 5).await;
    let back = wait_task(&e, &t.id, |t| t.returns == 1 && t.status == "running").await;
    let msg = e.fake.sent_to(&back.session_id.unwrap()).last().cloned().unwrap();
    assert!(msg.contains("Визуальная проверка") && msg.contains("экран") && msg.contains("VISUAL_OUT"), "{msg}");
    assert_eq!(load_run(&e.desk, "mega", &t.id).unwrap().status, "fail");
    assert!(!e.repo.join("shot.png").exists() || image::open(e.repo.join("shot.png")).unwrap().to_rgba8().get_pixel(0, 0)[0] == 255, "не влита");
}

#[tokio::test]
async fn diff_without_review_goes_to_curator_or_fails_when_asked() {
    let tmp = tempfile::tempdir().unwrap();
    let log = tmp.path().join("runs.log");
    // Ревью выключено: разница не держит слияние, куратору — снимки.
    let e = env_v(json!({ "visual": { "checks": [{ "name": "экран", "command": fake_cmd(&log) }] } }));
    let t = task_with_shot(&e, "без ревью", 10).await;
    let done = wait_task(&e, &t.id, |t| t.status == "done").await;
    assert!(done.history.iter().any(|h| h.kind == "note" && h.text.contains("ревью выключено, посмотри снимки")), "{:#?}", done.history);
    // failOnDiff — разница сверх порога возвращает задачу.
    let e = env_v(json!({ "visual": { "failOnDiff": true, "checks": [{ "name": "экран", "command": fake_cmd(&log) }] } }));
    let t = task_with_shot(&e, "строго", 10).await;
    let back = wait_task(&e, &t.id, |t| t.returns == 1 && t.status == "running").await;
    let msg = e.fake.sent_to(&back.session_id.unwrap()).last().cloned().unwrap();
    assert!(msg.contains("сверх порога") && msg.contains("экран / main.png"), "{msg}");
    // Нет изменений под onlyIf — снимки не идут.
    let e = env_v(json!({ "visual": { "checks": [{ "name": "экран", "command": "exit 1", "onlyIf": "web/**" }] } }));
    let t = task_with_shot(&e, "мимо", 10).await;
    wait_task(&e, &t.id, |t| t.status == "done").await;
    assert_eq!(load_run(&e.desk, "mega", &t.id).unwrap().status, "skipped");
}
