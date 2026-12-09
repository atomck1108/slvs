//! Уровень рассуждения сессии (задачи или куратора): свой уровень или `board.effort`, разложенный
//! на модель (`models::effort`): флаг `--effort`, вариант модели или «не применяется».

use crate::models::effort::{self, Applied};
use crate::Desk;

/// Итог для запуска сессии.
pub(crate) struct Effort {
    /// Свой уровень (задачи или куратора), с которым запущена сессия; `None` — доски.
    pub explicit: Option<&'static str>,
    /// `setup.effort`.
    pub flag: Option<String>,
    /// Модель запуска (у варианта — его id).
    pub model: Option<String>,
    /// Для карточки: «--effort=low», «вариант модели …», «не применяется к …».
    pub note: String,
}

/// Уровень доски (`board.effort`); непонятное значение — `high`.
pub(crate) fn board_level(desk: &Desk) -> &'static str {
    effort::level(&desk.config().board.effort).unwrap_or("high")
}

/// Уровень задачи или куратора `own` (`None` — доски) для модели `model`. Вариант модели берётся
/// только при своём уровне и `variants` (у запасной модели при сбое — нет: цепочку не трогаем).
pub(crate) async fn resolve(desk: &Desk, own: Option<&str>, model: Option<String>, variants: bool) -> Effort {
    let explicit = own.and_then(effort::level);
    let level = explicit.unwrap_or_else(|| board_level(desk));
    let ids = if explicit.is_some() && variants && !effort::takes_flag(model.as_deref()) {
        match desk.models.get(desk.env.clone(), desk.config().claude.models.clone(), false).await {
            Ok(info) => info.models.into_iter().map(|m| m.id).collect(),
            Err(_) => vec![],
        }
    } else {
        vec![]
    };
    let applied = effort::apply(model.as_deref(), level, &ids, explicit.is_some() && variants);
    let note = applied.note(model.as_deref());
    match applied {
        Applied::Flag(l) => Effort { explicit, flag: Some(l.to_string()), model, note },
        Applied::Variant(id) => Effort { explicit, flag: None, model: Some(id), note },
        Applied::Skip => Effort { explicit, flag: None, model, note },
    }
}

/// Нужен перезапуск: уровень `want` (свой или `None` — доски) не тот, с которым запущена сессия
/// (`launched`). Claude — сравнение уровней (уровень, равный доске, перезапуска не просит); другим
/// моделям — свой уровень или нет (вариант модели берётся только при своём).
pub(crate) fn differs(desk: &Desk, model: Option<&str>, want: Option<&str>, launched: Option<&str>) -> bool {
    let (want, launched) = (want.and_then(effort::level), launched.and_then(effort::level));
    if effort::takes_flag(model) {
        let b = board_level(desk);
        want.unwrap_or(b) != launched.unwrap_or(b)
    } else {
        want != launched
    }
}

/// На границе фазы: уровень задачи сменили (`move_task effort`, карточка) — свободную сессию
/// перезапустить с `--resume` на новом уровне (флаг CLI задаётся только при запуске процесса).
/// Возвращает id сессии (новый при перезапуске).
pub(crate) async fn apply_task(desk: &std::sync::Arc<Desk>, pid: &str, task_id: &str, sid: &str) -> String {
    use crate::claude_api::SessionStatus;
    let backend = desk.claude();
    let (Ok(t), Some(state)) = (desk.board.task(pid, task_id), backend.session(sid)) else { return sid.to_string() };
    if state.status != SessionStatus::Idle || !differs(desk, state.model.as_deref(), t.effort.as_deref(), t.launched_effort.as_deref()) {
        return sid.to_string();
    }
    let note = format!("уровень рассуждения: {} → {}", t.launched_effort.as_deref().unwrap_or("доски"), t.effort.as_deref().unwrap_or("доски"));
    let r: anyhow::Result<String> = async {
        let agent = super::super::memory::Agent::Task(task_id.to_string());
        super::super::memory::checkpoint_before(desk, pid, &agent, "перед сменой уровня рассуждения").await;
        super::super::memory::mark_session(desk, &state, &note);
        desk.board.update_task(pid, task_id, |t| t.session_id = None)?;
        backend.close_session(sid).await;
        let ctx = super::super::engine::ctx(desk, pid)?;
        Ok(super::super::engine::ensure_task_session(desk, &ctx, task_id).await?.id)
    }
    .await;
    match r {
        Ok(id) => {
            desk.board.log(pid, task_id, "model", &note);
            id
        }
        Err(e) => {
            desk.board.log(pid, task_id, "model", &format!("{note}: не вышло ({e:#})"));
            match super::super::engine::ctx(desk, pid) {
                Ok(ctx) => super::super::engine::ensure_task_session(desk, &ctx, task_id).await.map(|s| s.id).unwrap_or_else(|_| sid.to_string()),
                Err(_) => sid.to_string(),
            }
        }
    }
}
