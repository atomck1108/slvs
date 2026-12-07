//! Пункты плана куратора, ждущие внешний запуск CI (GitHub Actions, `Step::ci`, ставит
//! `plan_update`/`plan_step` с `ci_run`): панель раз в минуту спрашивает `gh run view` и, когда
//! запуск завершился, записывает итог в пункт и присылает куратору заметку «[доска] CI …» (будит).
//! Слежка живёт в плане (память куратора на диске) — переживает перезапуск панели и куратора;
//! своего цикла `gh run watch` куратору держать не нужно. Пока пункт ждёт идущий запуск, запасная
//! проверка (`autopilot::stall_reason`) не считает его застоем.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::github::RunView;
use crate::Desk;

use super::memory::{Agent, CiRun};

/// Как часто спрашивать статус запусков.
const EVERY: Duration = Duration::from_secs(60);
/// Столько ошибок `gh` подряд по одному запуску — итог `unknown`, куратору заметка с ошибкой.
const MAX_ERRORS: u32 = 5;

fn errors() -> &'static Mutex<HashMap<String, u32>> {
    static E: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    E.get_or_init(Default::default)
}

pub async fn run_loop(desk: Arc<Desk>) {
    loop {
        tokio::time::sleep(EVERY).await;
        check_all(&desk).await;
    }
}

/// Пункты плана куратора, ждущие идущий запуск CI: (пункт, запуск).
pub fn watched(desk: &Desk, pid: &str) -> Vec<(u32, CiRun)> {
    desk.board.memory.with(pid, &Agent::Curator, |m| m.plan.steps.iter().filter(|s| s.waits_ci()).filter_map(|s| Some((s.id, s.ci.clone()?))).collect())
}

async fn check_all(desk: &Arc<Desk>) {
    let cfg = desk.config();
    let pids: Vec<String> = cfg.projects.iter().filter(|p| super::native(&cfg, &p.id)).map(|p| p.id.clone()).collect();
    drop(cfg);
    for pid in pids {
        for (item, run) in watched(desk, &pid) {
            let key = format!("{}#{pid}#{item}#{}", desk.paths.data_dir.display(), run.id);
            match crate::github::run_view(&run.repo, run.id).await {
                Ok(v) => {
                    errors().lock().unwrap().remove(&key);
                    if v.status == "completed" {
                        finish(desk, &pid, item, run.id, &v, None).await;
                    }
                }
                Err(e) => {
                    let n = {
                        let mut m = errors().lock().unwrap();
                        let n = m.entry(key.clone()).or_default();
                        *n += 1;
                        *n
                    };
                    tracing::warn!("CI {}#{} (план {pid}, пункт {item}): {e:#}", run.repo, run.id);
                    if n >= MAX_ERRORS {
                        errors().lock().unwrap().remove(&key);
                        let err = format!("{e:#}");
                        finish(desk, &pid, item, run.id, &RunView { status: "completed".into(), conclusion: "unknown".into(), ..Default::default() }, Some(&err)).await;
                    }
                }
            }
        }
    }
}

/// Запуск `run_id` пункта `item` завершился: итог — в пункт (один раз), заметка куратору с
/// пробуждением. `false` — пункт уже не ждёт этот запуск (снят, сделан, итог записан раньше).
pub async fn finish(desk: &Arc<Desk>, pid: &str, item: u32, run_id: u64, v: &RunView, error: Option<&str>) -> bool {
    let conclusion = if v.conclusion.trim().is_empty() { "unknown" } else { v.conclusion.trim() };
    let run = desk.board.memory.update(pid, &Agent::Curator, |m| {
        let s = m.plan.steps.iter_mut().find(|s| s.id == item && s.waits_ci() && s.ci.as_ref().is_some_and(|c| c.id == run_id))?;
        let c = s.ci.as_mut()?;
        c.conclusion = Some(conclusion.to_string());
        if let Some(n) = [&v.name, &v.display_title].into_iter().map(|n| n.trim()).find(|n| !n.is_empty()) {
            c.name = Some(n.to_string());
        }
        if !v.url.trim().is_empty() {
            c.url = v.url.trim().to_string();
        }
        Some(c.clone())
    });
    let Some(run) = run else { return false };
    super::session::changed(desk, pid);
    super::session::post_curator(desk, pid, &note(item, &run, error), true).await;
    true
}

/// «[доска] CI <name> #<id>: success, <url> (пункт плана [3])».
pub fn note(item: u32, run: &CiRun, error: Option<&str>) -> String {
    let name = run.name.as_deref().unwrap_or(&run.repo);
    let result = match error {
        Some(e) => format!("итог узнать не удалось ({})", super::store::clip(e, 200)),
        None => run.conclusion.clone().unwrap_or_else(|| "unknown".into()),
    };
    format!("[доска] CI {name} #{}: {result}, {} (пункт плана [{item}])", run.id, run.url)
}
