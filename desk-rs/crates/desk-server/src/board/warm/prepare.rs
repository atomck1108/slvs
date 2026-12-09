use std::path::Path;

use serde_json::Value;

use super::fsutil::{copy_capped, dir_size, ignored};
use super::node::node_modules;
use super::pkg::{pkg_cache_env, tool_cache_dir};
use super::plan::{plan, repo_cache, Plan};
use super::settings::{settings, WarmSettings};
use super::target::{seed_target, SEEDED};

const PREPARED: &str = "prepared";

/// Выполнить план: копии и засев. Повторный запуск ничего не копирует заново.
pub async fn execute(plan: &Plan, wt: &Path, cache: &Path, s: &WarmSettings) -> Vec<String> {
    let mut notes = plan.notes.clone();
    let budget = || s.cache_max_bytes.saturating_sub(dir_size(cache)).min(s.free_budget);
    for (src, dst, need_ignored) in &plan.copies {
        if !src.exists() || dst.exists() {
            continue;
        }
        if *need_ignored && !ignored(wt, dst).await {
            notes.push(format!("{}: не скопировано — git не игнорирует эту папку", dst.display()));
            continue;
        }
        notes.push(copy_capped(src, dst, s.copy_budget()).await);
    }
    for n in &plan.node {
        if n.src.exists() && !n.dst.exists() {
            notes.extend(node_modules(n, wt, &plan.env, s).await);
        }
    }
    if let Some((src, dst)) = &plan.target_seed {
        if !dst.join(SEEDED).exists() {
            let b = budget();
            notes.extend(seed_target(src, dst, b, &plan.local_crates).await);
        }
    }
    notes
}

/// Команды подготовки: один раз на worktree, `sh -c` в worktree, общий таймаут. Ошибка не мешает агенту.
pub async fn run_prepare(wt: &Path, task_cache: &Path, s: &WarmSettings, env: &[(String, String)]) -> Vec<String> {
    if s.prepare.is_empty() || task_cache.join(PREPARED).exists() {
        return vec![];
    }
    let mut notes = Vec::new();
    let deadline = std::time::Instant::now() + s.prepare_timeout;
    let mut ok = true;
    for c in &s.prepare {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            notes.push(format!("подготовка «{c}»: не запущена — время вышло"));
            ok = false;
            break;
        }
        let mut cmd = desk_claude::command::shell_command(c);
        cmd.current_dir(wt).stdin(std::process::Stdio::null()).kill_on_drop(true).envs(env.iter().map(|(k, v)| (k, v)));
        let t = std::time::Instant::now();
        let failed = match tokio::time::timeout(left, cmd.output()).await {
            Ok(Ok(out)) if out.status.success() => {
                notes.push(format!("подготовка «{c}»: ок за {:.1} с", t.elapsed().as_secs_f64()));
                continue;
            }
            Ok(Ok(out)) => {
                let err = String::from_utf8_lossy(&out.stderr);
                let err = err.trim();
                let tail: String = err.chars().skip(err.chars().count().saturating_sub(400)).collect();
                format!("подготовка «{c}»: код {} — {tail}", out.status.code().unwrap_or(-1))
            }
            Ok(Err(e)) => format!("подготовка «{c}»: не запустилась: {e}"),
            Err(_) => format!("подготовка «{c}»: таймаут {} с", s.prepare_timeout.as_secs()),
        };
        notes.push(failed);
        ok = false;
        break;
    }
    let _ = std::fs::create_dir_all(task_cache);
    let _ = std::fs::write(task_cache.join(PREPARED), if ok { "ok" } else { "failed" });
    notes
}

/// Прогрев worktree задачи перед запуском агента: возвращает окружение для сессии.
pub async fn prepare_worktree(desk: &crate::Desk, pid: &str, task: &str, repo_name: &str, repo: &Path, wt: &Path) -> Vec<(String, String)> {
    let mut s = settings(&desk.paths.data_dir, pid);
    let cache = repo_cache(&desk.paths.data_dir, pid, repo_name);
    // Места мало — сначала авточистка (с предупреждением владельцу), копии — не ниже порога.
    if s.auto {
        let (budget, note) = crate::disk::before_warm(desk).await;
        s.free_budget = budget;
        if let Some(n) = note {
            desk.board.log(pid, task, "warm", &n);
        }
    }
    let owner_target = desk.env.var("CARGO_TARGET_DIR");
    let cfg = desk.config();
    let legacy = cfg.board.warmup.get(pid);
    let mut p = plan(repo, wt, &cache, &s, owner_target.as_deref(), legacy);
    if s.auto {
        let (env, n) = pkg_cache_env(repo, &|k| desk.env.var(k), &tool_cache_dir);
        p.env.extend(env);
        p.notes.extend(n);
    }
    let mut notes = execute(&p, wt, &cache, &s).await;
    let task_cache = cache.join("tasks").join(wt.file_name().unwrap_or_default());
    let setup = super::setup::setup_for(&desk.paths.data_dir, pid, repo_name);
    notes.extend(super::setup::apply(&setup, repo, wt, &task_cache, &s, &p.env).await);
    notes.extend(run_prepare(wt, &task_cache, &s, &p.env).await);
    if let Some(w) = legacy.filter(|w| !w.env.is_empty()) {
        legacy_settings_env(repo, wt, &w.env).await;
    }
    for n in &notes {
        tracing::info!("доска: прогрев {pid}/{task}: {n}");
        desk.board.log(pid, task, "warm", n);
    }
    p.env
}

/// `board.warmup.<проект>.env` из конфига — ещё и в `.claude/settings.local.json` worktree, как раньше.
async fn legacy_settings_env(repo: &Path, wt: &Path, env: &[(String, String)]) {
    let file = wt.join(".claude").join("settings.local.json");
    let mut v: Value = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| serde_json::json!({}));
    for (k, val) in env {
        v["env"][k] = serde_json::json!(val);
    }
    let _ = std::fs::create_dir_all(wt.join(".claude"));
    if let Err(e) = std::fs::write(&file, serde_json::to_string_pretty(&v).unwrap_or_default()) {
        tracing::warn!("доска: окружение агента {}: {e}", file.display());
    }
    let _ = super::gitops::exclude(repo, ".claude/settings.local.json").await;
}
