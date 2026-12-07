//! Действия с задачами доски — один путь для кнопок панели и для текста (инструменты куратора и
//! чата проекта). Те же переходы, подготовка запуска (маршрутизатор, модель), промпты фаз, worktree и
//! заметки; различие только в правах: что владелец делает кнопкой сам, куратору и чату — через ворота
//! качества или карточку владельцу («Ждут решения»).
//!
//! | действие | владелец (кнопка) | куратор, чат (текст) |
//! |---|---|---|
//! | запуск, переходы, Review, Done без слияния | сам | сам |
//! | Done со слиянием | без ворот качества | через ворота качества; `skip_gate` — карточка владельцу |
//! | разморозка | сам | не сверх бюджета (`budget::guard_unfreeze`) |
//! | PR (push ветки) | сам | карточка владельцу: публикация — его решение |
//! | удалить задачу | сам | куратор — сам, чат — нет |
//!
//! | статус и новая задача Redmine | сам (диалог) | карточка владельцу «Подтвердить / Изменить / Отмена» |
//!
//! Кнопки доски в Redmine не пишут. Запись в Redmine — только статус и создание задачи
//! (`redmine_actions.rs`), и только владельцем: из текста — подготовленная карточка ему.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use serde_json::{json, Value};

use crate::Desk;

use super::engine;

/// Кто действует.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// Владелец: кнопка в панели.
    Owner,
    /// Куратор проекта (MCP доски).
    Curator,
    /// Обычный чат проекта (задача Redmine, задача проекта).
    Chat,
    /// Внешний агент по токену (`external.rs`): Claude Code или Codex из терминала.
    External,
}

impl Who {
    fn label(self) -> &'static str {
        match self {
            Who::Owner => "владелец",
            Who::Curator => "куратор",
            Who::Chat => "чат проекта",
            Who::External => "внешний агент",
        }
    }
}

/// Действия, после которых стартует (или поднимается) агент задачи.
pub fn launches(action: &str) -> bool {
    matches!(action, "research" | "move_to_planning" | "move_to_running" | "move_forward" | "resume")
}

/// Имя перехода: `planning` → `move_to_planning` (как пишет модель), остальные — как есть.
pub fn normalize(action: &str) -> String {
    let a = action.trim();
    if a.starts_with("move_") || matches!(a, "resume" | "research" | "escalate_to_user") {
        a.to_string()
    } else {
        format!("move_to_{a}")
    }
}

/// Карточка владельцу: задача ждёт его решения (то, что владелец делает сам кнопкой).
fn ask_owner(desk: &Arc<Desk>, pid: &str, id: &str, who: Who, what: &str) -> anyhow::Result<Value> {
    desk.board.update_task(pid, id, |t| {
        t.phase_status = Some("blocked".into());
        t.blocked_reason = Some(format!("нужен владелец: {what}"));
    })?;
    desk.board.log(pid, id, "escalate", &format!("{}: {what} — решает владелец", who.label()));
    super::decisions::task_escalated(desk, pid, id);
    super::session::changed(desk, pid);
    Ok(json!({ "ok": true, "askedOwner": true, "text": format!("Это решает владелец: {what}. Ему ушла карточка в «Ждут решения»; сделает кнопкой на доске.") }))
}

/// Переход задачи (кнопки «в Planning / Running / Review / Done», «Вернуть в работу»; `move_task`).
/// Запуск агента готовится одинаково (маршрутизатор, модель запуска), промпт фазы — `engine`.
pub async fn move_task(desk: &Arc<Desk>, pid: &str, id: &str, action: &str, model: Option<&str>, skip_gate: bool, who: Who) -> anyhow::Result<Value> {
    let action = normalize(action);
    if action == "move_to_done_and_merge" && skip_gate && who != Who::Owner {
        return ask_owner(desk, pid, id, who, "влить без ворот качества");
    }
    let route = if launches(&action) || model.is_some() { engine::prepare_start(desk, pid, id, model).await? } else { None };
    let result = if action == "move_to_done_and_merge" {
        let wait = if who == Who::Owner { None } else { Some(MERGE_WAIT) };
        merge_detached(desk, pid, id, who == Who::Owner, wait).await?
    } else {
        engine::move_task(desk, pid, id, &action, who == Who::Owner).await?
    };
    if route.is_some() || model.is_some() {
        return Ok(json!({ "result": result, "route": route }));
    }
    Ok(result)
}

/// Сколько куратор или чат ждут ответа на слияние с воротами качества. MCP-клиент рвёт запрос
/// примерно через минуту; дальше ворота идут сами, а итог приходит заметкой куратору.
pub const MERGE_WAIT: Duration = Duration::from_secs(40);

const WAITING: u8 = 0;
const ANSWERED: u8 = 1;
const LATE: u8 = 2;

/// Слияние идёт отдельной задачей tokio. Ворота качества (проверки, ревью) идут минутами, а процессы
/// проверок гасятся вместе с future (`kill_on_drop`). Без этого обрыв запроса (таймаут
/// MCP-клиента, перезагрузка страницы) обрывал проверки на середине: задача оставалась без итога.
/// `wait` — сколько ждать итога в ответе. Не дождались — ответ «идёт», итог уходит заметкой куратору.
pub(crate) async fn merge_detached(desk: &Arc<Desk>, pid: &str, id: &str, owner: bool, wait: Option<Duration>) -> anyhow::Result<Value> {
    let state = Arc::new(AtomicU8::new(WAITING));
    let (d, p, i, st) = (desk.clone(), pid.to_string(), id.to_string(), state.clone());
    let mut job = tokio::spawn(async move {
        let r = engine::move_task(&d, &p, &i, "move_to_done_and_merge", owner).await;
        // Ответ уже ушёл без итога — итог заметкой (она же будит куратора).
        if st.compare_exchange(WAITING, ANSWERED, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            super::session::curator_note(&d, &p, &i, &merge_outcome(&r), true).await;
        }
        r
    });
    let joined = |r: Result<anyhow::Result<Value>, tokio::task::JoinError>| r.unwrap_or_else(|e| Err(anyhow::anyhow!("слияние упало: {e}")));
    let Some(wait) = wait else { return joined(job.await) };
    // Запрос оборвали раньше ответа — итог тоже заметкой.
    let _late = Late(state.clone());
    match tokio::time::timeout(wait, &mut job).await {
        Ok(r) => joined(r),
        // Итог успел прийти между таймаутом и отметкой — отдаём его.
        Err(_) if state.compare_exchange(WAITING, LATE, Ordering::SeqCst, Ordering::SeqCst).is_err() => joined(job.await),
        Err(_) => Ok(json!({
            "ok": true,
            "pending": true,
            "text": "Ворота качества ещё идут (проверки, ревью). Слияние продолжится само; итог придёт заметкой [доска]. Повторно не вызывайте.",
        })),
    }
}

/// Отметка «ответ ушёл без итога», когда future ответа бросили (обрыв запроса).
struct Late(Arc<AtomicU8>);

impl Drop for Late {
    fn drop(&mut self) {
        let _ = self.0.compare_exchange(WAITING, LATE, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// Итог слияния для заметки куратору.
fn merge_outcome(r: &anyhow::Result<Value>) -> String {
    match r {
        Ok(v) if v["waitingOwner"] == true => format!("слияние ждёт владельца: {}", v["why"].as_str().unwrap_or("")),
        Ok(v) if v["ok"] == false => format!("слияние: ворота качества не пропустили — {}", v["why"].as_str().unwrap_or("см. задачу")),
        Ok(v) if v["merged"] == true => "слияние: ворота пройдены, влита и в Done".into(),
        Ok(_) => "слияние: ворота пройдены, в Done (вливать было нечего)".into(),
        Err(e) => format!("слияние не вышло: {e:#}"),
    }
}

/// «Запустить» из Backlog (`start_task`): planning (по умолчанию) или running.
pub async fn start(desk: &Arc<Desk>, pid: &str, id: &str, phase: &str, model: Option<&str>, who: Who) -> anyhow::Result<Value> {
    let action = if phase == "running" { "move_to_running" } else { "move_to_planning" };
    move_task(desk, pid, id, action, model, false, who).await
}

/// Важность и место в очереди.
pub fn set_priority(desk: &Arc<Desk>, pid: &str, id: &str, level: &str, before: Option<&str>) -> anyhow::Result<Value> {
    engine::set_priority(desk, pid, id, level, before)
}

/// Заморозить или разморозить. Не владелец не размораживает задачу сверх её бюджета.
pub async fn freeze(desk: &Arc<Desk>, pid: &str, id: &str, frozen: bool, who: Who) -> anyhow::Result<Value> {
    if !frozen && who != Who::Owner {
        super::budget::guard_unfreeze(desk, pid, id)?;
    }
    engine::freeze_task(desk, pid, id, frozen).await
}

/// Остановить агента.
pub async fn cancel(desk: &Arc<Desk>, pid: &str, id: &str) -> anyhow::Result<Value> {
    engine::cancel_task(desk, pid, id).await
}

/// Удалить задачу с доски (ветка остаётся). Чату проекта — нельзя.
pub async fn delete(desk: &Arc<Desk>, pid: &str, id: &str, who: Who) -> anyhow::Result<Value> {
    if who == Who::Chat {
        bail!("Удалить задачу с доски могут владелец или куратор");
    }
    engine::delete_task(desk, pid, id).await
}

/// «Сменить статус» (и приоритет) задачи Redmine: владелец — сам, куратор и чат — карточкой владельцу.
pub async fn redmine_set_status(desk: &Arc<Desk>, pid: &str, a: &Value, who: Who) -> anyhow::Result<Value> {
    if who == Who::Owner {
        let issue = a.get("issue").and_then(Value::as_i64).ok_or_else(|| anyhow::anyhow!("Нужен issue"))?;
        let status = a.get("statusId").or(a.get("status")).and_then(Value::as_i64);
        let priority = a.get("priorityId").or(a.get("priority")).and_then(Value::as_i64);
        if status.is_none() && priority.is_none() {
            anyhow::bail!("Нужен statusId или priorityId");
        }
        return crate::redmine_actions::set_status(desk, pid, issue, status, priority, a.get("notes").and_then(Value::as_str), "ui").await;
    }
    crate::redmine_actions::prepare_status(desk, pid, a, who.label()).await
}

/// Создать задачу в Redmine: владелец — сам, куратор и чат — карточкой владельцу.
pub async fn redmine_create_issue(desk: &Arc<Desk>, pid: &str, a: &Value, who: Who) -> anyhow::Result<Value> {
    if who == Who::Owner {
        return crate::redmine_actions::create_now(desk, pid, a, "ui").await;
    }
    crate::redmine_actions::prepare_create(desk, pid, a, who.label()).await
}

/// PR задачи (push ветки и PR/MR). Публикация — решение владельца: куратору и чату — карточка ему.
pub async fn open_pr(desk: &Arc<Desk>, pid: &str, id: &str, who: Who) -> anyhow::Result<Value> {
    if who != Who::Owner {
        desk.board.task(pid, id)?;
        return ask_owner(desk, pid, id, who, "открыть PR (push ветки)");
    }
    engine::open_pr(desk, pid, id).await
}
