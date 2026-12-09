//! S.L.V.S. как проект панели: доска улучшает саму себя в клоне, из которого приложение поставлено.
//!
//! * «Добавить S.L.V.S. как проект» (страница настроек, `POST /api/settings/self-project`): запись
//!   проекта из `DATA_DIR/install.json` — id `slvs`, репозиторий — клон установки. Дальше это обычный
//!   проект: всё правится на странице настроек.
//! * После слияния задачи (`engine::finish`): если включено `pushMerges` (запись проекта, на лету) и
//!   политика git — `merge`, рабочая ветка уходит в origin (`git push`, без force). Если репозиторий —
//!   клон установки, проверка обновления запускается сразу: плашка «есть локальные изменения —
//!   обновить?». Сама панель не ставится: обновление — только кнопкой владельца, чтобы слияние не
//!   закрыло работающие сессии неожиданно.
//! * «Обновить» при своих коммитах в клоне, когда origin ушёл вперёд (`update/merge_task.rs`), — в
//!   проекте с клоном установки заводится задача «Обновление до …» со слиянием в её worktree.
//!
//! Ничего не завязано на id `slvs`: защита путей (`protected.rs`) и отправка слияний — общие
//! настройки проекта, клон установки узнаётся по пути репозитория.

use std::path::Path;
use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::config::GitPolicy;
use crate::update::InstallInfo;
use crate::Desk;

use super::store::Task;
use super::{engine, gitops, session, ProjectCtx};

/// Ключ записи проекта: отправлять слияния задач в origin (на лету).
pub const LIVE_KEY: &str = "pushMerges";
pub const ID: &str = "slvs";
pub const NAME: &str = "S.L.V.S.";
/// Общий харнес агентов в клоне: правки влияют на все проекты.
pub const HARNESS_PATHS: [&str; 6] = ["/AGENTS.md", "/CLAUDE.md", ".claude/**", "memory/**", "scripts/**", "/harness.yaml"];

/// Запись проекта S.L.V.S. для клона установки.
pub fn entry(info: &InstallInfo) -> Value {
    let repo = info.repo.trim_end_matches('/');
    json!({
        "id": ID,
        "name": NAME,
        "repos": [{ "name": "slvs", "path": repo }],
        "defaultRepo": "slvs",
        "claude": { "cwd": repo },
        "git": "merge",
        "autonomy": "project",
        "mcpPerTask": super::mcp_pick::AUTO,
        "codeGraph": { "enabled": true },
        LIVE_KEY: true,
        super::protected::LIVE_KEY: HARNESS_PATHS,
        "quality": {
            "checks": [
                { "name": "clippy (desk-rs)", "command": "cd desk-rs && cargo clippy --all-targets -q", "timeout": 1800, "onlyIf": "desk-rs/**" },
                { "name": "cargo test (desk-rs)", "command": "cd desk-rs && cargo test --workspace", "timeout": 3600, "onlyIf": "desk-rs/**" },
                { "name": "веб (workspaCE)", "command": "cd workspaCE && yarn typecheck && yarn test && yarn build", "timeout": 1800, "onlyIf": "workspaCE/**" }
            ]
        }
    })
}

fn same_dir(a: &str, b: &str) -> bool {
    let canon = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| Path::new(p.trim_end_matches('/')).to_path_buf());
    canon(a) == canon(b)
}

/// Id проекта панели с клоном установки (`None` — такого проекта нет). Веб по нему предлагает в
/// проекте S.L.V.S. подключить свой репозиторий, пока у клона нет `origin` (установка из архива).
pub fn panel_id(desk: &Desk) -> Option<String> {
    let info = desk.updater.install_info()?;
    let store = crate::project_store::current_store(desk).ok()?;
    store["projects"].as_array()?.iter().find_map(|p| {
        let id = p["id"].as_str()?;
        let is_clone = p["repos"].as_array().into_iter().flatten().any(|r| r.as_str().or(r["path"].as_str()).is_some_and(|path| same_dir(path, &info.repo)))
            || p["claude"]["cwd"].as_str().is_some_and(|c| same_dir(c, &info.repo));
        (id == ID || is_clone).then(|| id.to_string())
    })
}

/// Есть ли проект с клоном установки (по id или по пути репозитория).
fn added(store: &Value, info: Option<&InstallInfo>) -> bool {
    store["projects"].as_array().into_iter().flatten().any(|p| {
        p["id"].as_str() == Some(ID)
            || info.is_some_and(|i| {
                p["repos"].as_array().into_iter().flatten().any(|r| r.as_str().or(r["path"].as_str()).is_some_and(|path| same_dir(path, &i.repo)))
                    || p["claude"]["cwd"].as_str().is_some_and(|c| same_dir(c, &i.repo))
            })
    })
}

/// Отметка хранилища: проект S.L.V.S. уже предлагался по умолчанию (добавлен сам или был). После
/// неё он сам не добавляется — удалённый владельцем проект не возвращается.
pub const DEFAULT_MARK: &str = "selfProjectAdded";

/// S.L.V.S. есть у всех по умолчанию: при старте, если панель поставлена из git-клона
/// (`install.json`) и проекта ещё не было, он добавляется в хранилище. `true` — хранилище поменялось.
pub fn ensure_default(data_dir: &Path, store: &mut Value) -> bool {
    if store[DEFAULT_MARK].as_bool() == Some(true) || !store["projects"].is_array() {
        return false;
    }
    let Some(info) = std::fs::read_to_string(data_dir.join(crate::update::INSTALL_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<InstallInfo>(&t).ok())
        .filter(|i| !i.repo.is_empty() && Path::new(&i.repo).join(".git").exists())
    else {
        return false;
    };
    if !added(store, Some(&info)) {
        if let Some(list) = store["projects"].as_array_mut() {
            list.push(entry(&info));
            tracing::info!("S.L.V.S. добавлен проектом по умолчанию ({})", info.repo);
        }
    }
    store[DEFAULT_MARK] = json!(true);
    true
}

/// Для страницы настроек: можно ли добавить S.L.V.S. и откуда.
pub fn view(desk: &Desk, store: &Value) -> Value {
    let info = desk.updater.install_info();
    json!({
        "installed": info.is_some(),
        "repo": info.as_ref().map(|i| i.repo.clone()),
        "branch": info.as_ref().map(|i| i.branch.clone()),
        "added": added(store, info.as_ref()),
    })
}

/// `POST /api/settings/self-project` — добавить S.L.V.S. проектом из `install.json`.
async fn route_create(State(desk): State<AppState>) -> Result<Response, ApiError> {
    let info = desk
        .updater
        .install_info()
        .ok_or_else(|| ApiError::new(409, "S.L.V.S. поставлен не из клона: нет install.json. Поставьте его скриптом desk-rs/scripts/install-linux.sh из git-клона — тогда его можно добавить проектом."))?;
    if !Path::new(&info.repo).join(".git").exists() {
        return Err(ApiError::new(409, format!("Клона из install.json нет: {}", info.repo)));
    }
    let _lock = crate::project_store::store_lock();
    let mut store = crate::project_store::current_store(&desk)?;
    if added(&store, Some(&info)) {
        return Err(ApiError::new(409, "S.L.V.S. уже есть в проектах"));
    }
    store["projects"].as_array_mut().ok_or_else(|| ApiError::new(500, "Хранилище повреждено"))?.push(entry(&info));
    let cfg = crate::project_store::validate(&desk, &store)?;
    crate::project_store::save_store(&desk.paths.data_dir, &store).map_err(|e| ApiError::new(500, format!("{e:#}")))?;
    crate::project_store::apply(&desk, cfg);
    tracing::info!("S.L.V.S. добавлен проектом ({}) и работает", info.repo);
    Ok(Json(crate::project_store::view(&desk, &store)).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/settings/self-project", post(route_create))
}

fn push_merges(desk: &Desk, pid: &str) -> bool {
    super::tuning::entry(desk, pid).is_some_and(|e| e[LIVE_KEY].as_bool() == Some(true))
}

/// Задача влита (`engine::finish`): отправка в origin и проверка обновления клона установки. В фоне.
pub fn on_merge(desk: &Arc<Desk>, ctx: &ProjectCtx, t: &Task) {
    let (Some(repo), Some(base)) = (t.repo.clone(), t.base_branch.clone()) else { return };
    let push = ctx.git == GitPolicy::Merge && push_merges(desk, &ctx.id);
    let install = desk.updater.install_info().is_some_and(|i| same_dir(&i.repo, &repo));
    if !push && !install {
        return;
    }
    let (desk, pid, id) = (desk.clone(), ctx.id.clone(), t.id.clone());
    tokio::spawn(async move {
        if push {
            push_base(&desk, &pid, &id, Path::new(&repo), &base).await;
        }
        if install {
            desk.updater.check().await;
            desk.bus.emit(crate::types::DeskEvent::UpdateChanged { manual: false });
        }
    });
}

/// `git push <remote> <ветка>` (без force; remote — [`gitops::remote_name`] базы). Отказ — в историю задачи
/// и куратору; локальное слияние остаётся.
pub async fn push_base(desk: &Arc<Desk>, pid: &str, id: &str, repo: &Path, base: &str) -> bool {
    let remote = gitops::remote_name(repo, Some(base)).await;
    match gitops::git(repo, &["push", &remote, &format!("{base}:{base}")]).await {
        Ok(_) => {
            desk.board.log(pid, id, "push", &format!("{base} → {remote}"));
            true
        }
        Err(e) => {
            let why = format!("слияние не отправлено в {remote} ({base}): {e:#}");
            desk.board.log(pid, id, "push", &why);
            session::curator_note(desk, pid, id, &format!("{why} — локально влито; {remote}, видимо, ушёл вперёд: сольётся при «Обновить» или задачей на слияние"), false).await;
            false
        }
    }
}

/// Проект панели с клоном установки и имя репозитория клона в нём.
fn install_project(desk: &Desk, info: &InstallInfo) -> Option<(String, String)> {
    let cfg = desk.config();
    cfg.project_ids().into_iter().find_map(|pid| {
        let ctx = super::project_ctx(&cfg, &pid)?;
        let name = ctx.repos.iter().find(|(_, r)| same_dir(r, &info.repo))?.0.clone();
        Some((pid, name))
    })
}

/// «Обновить» при своих правках: задача «Обновление до …» в проекте с клоном установки — сразу в
/// работу (её завёл человек кнопкой). Worktree — от ветки установки; клон не трогается.
pub async fn create_update_task(desk: &Arc<Desk>, plan: &crate::update::UpdatePlan) -> Result<crate::update::Started, String> {
    let info = desk.updater.install_info().ok_or("Нет install.json")?;
    let (pid, repo) = install_project(desk, &info).ok_or(
        "Обновление поверх ваших правок идёт задачей доски в проекте S.L.V.S., а его нет: добавьте S.L.V.S. проектом (Настройки → «Добавить S.L.V.S. как проект») и нажмите «Обновить» ещё раз",
    )?;
    let (title, description, acceptance) = crate::update::task_text(plan);
    let conflicts = matches!(plan.preview, crate::update::MergePreview::Conflicts(_));
    let n = engine::NewTask {
        title,
        description,
        acceptance,
        repo: Some(repo),
        source: "update".into(),
        size: Some(if conflicts { "M" } else { "S" }.into()),
        ..Default::default()
    };
    let t = engine::create_task(desk, &pid, n).await.map_err(|e| format!("Задача обновления не заведена: {e:#}"))?;
    let base = info.branch.clone();
    let _ = desk.board.update_task(&pid, &t.id, |t| t.base_branch = Some(base));
    desk.updater.set_update_task(Some(&crate::update::UpdateTaskRecord {
        project: pid.clone(),
        task: t.id.clone(),
        target: plan.target.clone(),
        from: plan.current.clone(),
        created: crate::update::now_secs(),
    }));
    desk.board.log(&pid, &t.id, "update", &format!("origin/{} → {} (свои правки: {})", plan.branch, plan.branch, plan.local_count));
    if let Err(e) = engine::move_task(desk, &pid, &t.id, "move_to_running", true).await {
        tracing::warn!("задача обновления {} не запущена: {e:#}", t.id);
    }
    desk.bus.emit(crate::types::DeskEvent::UpdateChanged { manual: false });
    Ok(crate::update::Started::Task { project: pid, id: t.id.clone(), number: t.number })
}

/// Задача обновления для панели (`None` — её нет; удалённая с доски забывается).
pub async fn update_task_view(desk: &Desk) -> Option<crate::update::UpdateTaskView> {
    let rec = desk.updater.update_task()?;
    let Some(t) = desk.board.get(&rec.project).task(&rec.task).cloned() else {
        desk.updater.set_update_task(None);
        return None;
    };
    // Влита — если новая версия origin уже в ветке установки (не просто «ветка задачи в базе»:
    // пустая задача тоже в ней).
    let merged = t.status == "done"
        && match (&t.repo, &t.base_branch) {
            (Some(r), Some(base)) => gitops::git(Path::new(r), &["merge-base", "--is-ancestor", &rec.target, base]).await.is_ok(),
            _ => false,
        };
    let state = crate::update::task_state(&t.status, t.phase_status.as_deref(), merged);
    Some(crate::update::UpdateTaskView {
        project: rec.project,
        id: t.id.clone(),
        number: t.number,
        title: t.title.clone(),
        target: rec.target,
        state,
        reason: t.blocked_reason.clone().filter(|_| state == "blocked"),
    })
}
