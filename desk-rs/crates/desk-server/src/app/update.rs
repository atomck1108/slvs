//! Обновление S.L.V.S. (с ПК и привязанного телефона; prepare-restart — только с ПК).


use axum::body::Bytes;
use axum::extract::State;
use axum::routing::{get, post};
use axum::Router;
use serde_json::json;

use crate::desk::Desk;
use crate::types::*;

use super::{body_json, ok_json, ApiError, ApiResult, AppState};

/// Статус обновления для веба: заодно id проекта панели с клоном установки — по нему интерфейс
/// предлагает подключить свой репозиторий, пока у клона нет `origin` (установка из архива).
async fn update_status_with_project(desk: &Desk) -> crate::update::UpdateStatus {
    let mut s = desk.updater.status().await;
    s.install_project = crate::board::selfproj::panel_id(desk);
    s.update_task = crate::board::selfproj::update_task_view(desk).await;
    // Идёт задача обновления — второе «Обновить» не нужно: слияние и гейты идут там.
    if let Some(t) = s.update_task.as_ref().filter(|t| matches!(t.state, "running" | "blocked")) {
        s.can_apply = false;
        let n = t.number;
        s.blocked.get_or_insert_with(|| match desk.config().lang {
            crate::i18n::Lang::Ru => format!("Идёт задача обновления #{n} — дождитесь её слияния"),
            crate::i18n::Lang::En => format!("Update task #{n} is running — wait for it to merge"),
        });
    }
    s
}

async fn update_status(State(desk): State<AppState>) -> ApiResult {
    ok_json(update_status_with_project(&desk).await)
}

/// Проверка по запросу (кнопка, меню трея): событие `manual` — фронт скажет «последняя версия».
async fn update_check(State(desk): State<AppState>) -> ApiResult {
    desk.updater.check().await;
    desk.bus.emit(DeskEvent::UpdateChanged { manual: true });
    ok_json(update_status_with_project(&desk).await)
}

/// `POST /api/update/apply` — «Обновить»: сборка или задача обновления поверх своих правок
/// (`started`: `build` | `task`, у задачи — её проект и id).
async fn update_apply(State(desk): State<AppState>) -> ApiResult {
    let started = crate::update::start(&desk).await.map_err(|e| ApiError::new(409, e))?;
    let mut v = serde_json::to_value(update_status_with_project(&desk).await).unwrap_or_default();
    v["started"] = match started {
        crate::update::Started::Build => json!({ "kind": "build" }),
        crate::update::Started::Task { project, id, number } => json!({ "kind": "task", "project": project, "id": id, "number": number }),
    };
    ok_json(v)
}

/// `POST /api/update/rollback` — вернуть прежнюю сборку (`install-linux.sh --rollback`).
async fn update_rollback(State(desk): State<AppState>) -> ApiResult {
    desk.updater.rollback().await.map_err(|e| ApiError::new(409, e))?;
    ok_json(update_status_with_project(&desk).await)
}

#[derive(serde::Deserialize)]
struct ConnectRepoBody {
    url: String,
}

/// `POST /api/update/repository` — «Свой репозиторий»: `origin` клона установки и отправка ветки.
/// Ошибка отправки приходит текстом (origin при этом остаётся), после успеха проверка идёт из origin.
async fn update_connect(State(desk): State<AppState>, body: Bytes) -> ApiResult {
    let body: ConnectRepoBody = body_json(&body)?;
    if let Err(e) = desk.updater.connect_origin(&body.url).await {
        return Err(ApiError::new(409, e));
    }
    desk.bus.emit(DeskEvent::UpdateChanged { manual: true });
    ok_json(update_status_with_project(&desk).await)
}

/// `POST /api/update/prepare-restart` — скрипт обновления перед тем, как закрыть панель: снимок для
/// продолжения работы после запуска (`resume.rs`). Только с ПК (`PC_ONLY` в `access.rs`).
async fn update_prepare_restart(State(desk): State<AppState>) -> ApiResult {
    crate::resume::on_shutdown(&desk, "update");
    ok_json(json!({ "ok": true, "file": desk.paths.data_dir.join(crate::resume::FILE) }))
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/update", get(update_status))
        .route("/api/update/check", post(update_check))
        .route("/api/update/apply", post(update_apply))
        .route("/api/update/repository", post(update_connect))
        .route("/api/update/rollback", post(update_rollback))
        .route("/api/update/prepare-restart", post(update_prepare_restart))
}
