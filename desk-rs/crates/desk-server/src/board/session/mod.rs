//! Сессии доски: агент задачи (в её worktree) и куратор проекта; наблюдатель ленты задачи и
//! заметки куратору.

mod curator;
mod curator_watch;
pub(crate) mod effort;
mod notes;
mod task_start;
mod watch;

pub use curator::{
    adopt_curator, adopt_stored_curator, chat_slots, ensure_curator, ensure_curator_ui, pick_curator, reset_curator, restart_curator, revive_curator,
};
pub(crate) use curator::{release_curator, remember_closed};
pub use curator_watch::{lacks_board_mcp, may_restart_for_mcp};
pub use notes::{curator_note, curator_note_files, deliver_curator, owner_message, owner_to_curator, post_curator, post_curator_files};
pub use task_start::{own_model, start_task_session};
pub(in crate::board) use watch::set_phase;
pub use watch::watch_task;

use crate::claude_api::{SessionState, SessionStatus};
use crate::Desk;

use anyhow::anyhow;

use super::{prompts, ProjectCtx};

/// Инструменты MCP доски для сессий: без карточки разрешения.
const SLVS_TOOLS: &str = "mcp__slvs";

/// Ключ задачи у сессии агента: `board:<id>`.
pub fn task_key(id: &str) -> String {
    format!("board:{id}")
}

pub fn task_of_key(key: Option<&str>) -> Option<&str> {
    key.and_then(|k| k.strip_prefix("board:"))
}

/// Задача доски `pid` по ключу чата: `board:<id>` и ключ страницы «Задачи» `agtx:<id>` — у проекта
/// со своей доской это та же задача. Чат такой задачи — только её агент; иначе рядом появился бы
/// второй собеседник в основном дереве (без worktree и MCP доски).
pub fn board_task_of_key(desk: &Desk, pid: &str, key: Option<&str>) -> Option<String> {
    if let Some(id) = task_of_key(key) {
        return Some(id.to_string());
    }
    let key = key?;
    let b = desk.board.get(pid);
    if let Some(id) = key.strip_prefix("agtx:") {
        return b.tasks.iter().any(|t| t.id == id).then(|| id.to_string());
    }
    // Номер задачи Redmine (ключ вкладки «Задачи» у проекта с Redmine): задача уже на доске —
    // её чат и есть чат агента. Несколько задач доски с одним номером — открытая, затем свежая.
    let n: i64 = key.parse().ok().filter(|n| *n > 0)?;
    if !desk.config().project(pid).is_some_and(|p| p.redmine) {
        return None;
    }
    b.tasks
        .iter()
        .filter(|t| t.redmine == Some(n))
        .max_by(|a, b| (a.status != "done", &a.created_at).cmp(&(b.status != "done", &b.created_at)))
        .map(|t| t.id.clone())
}

/// Список чатов задачи доски для панели (ключ `board:<id>`, `agtx:<id>` или номер Redmine): у
/// задачи один чат — сессия её агента. Продолжить можно только текущий разговор агента и только
/// не в Done (прежний разговор Done открывает читалка, без подъёма агента со страницы).
pub fn task_chat_sessions(desk: &Desk, pid: &str, id: &str) -> crate::claude_api::SessionsForContext {
    let key = task_key(id);
    let backend = desk.claude();
    let active = backend.active_sessions(Some(pid), crate::claude_api::TaskFilter::Is(Some(&key)));
    let current = desk.board.task(pid, id).ok().filter(|t| t.status != "done").and_then(|t| t.sdk_session_id);
    let stored = current
        .filter(|c| !active.iter().any(|a| a.sdk_session_id.as_deref() == Some(c.as_str())))
        .and_then(|c| backend.find_stored_session(&c))
        .into_iter()
        .collect();
    crate::claude_api::SessionsForContext { active, stored, board: None }
}

/// Задача Redmine на доске: прежние чаты по её номеру (вкладка «Задачи», Redmine-карточка) —
/// первые части разговора её агента (`parts`): в панели одна лента, второго чата у задачи нет.
/// Повторный вызов ничего не меняет.
pub fn adopt_redmine_chats(desk: &Desk, pid: &str, id: &str) {
    let Ok(t) = desk.board.task(pid, id) else { return };
    let Some(n) = t.redmine else { return };
    let mut old = desk.claude().stored_sessions(pid, Some(&n.to_string()));
    if old.is_empty() {
        return;
    }
    old.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    let ids: Vec<String> = old.into_iter().map(|s| s.sdk_session_id).filter(|s| t.sdk_session_id.as_deref() != Some(s.as_str())).collect();
    desk.board.memory.update(pid, &super::memory::Agent::Task(id.to_string()), |m| {
        let fresh: Vec<String> = ids.iter().filter(|s| !m.parts.contains(s)).cloned().collect();
        m.parts.splice(0..0, fresh);
    });
}

/// Сессия жива (процесс CLI не закрыт).
pub fn alive(desk: &Desk, id: Option<&str>) -> Option<SessionState> {
    let s = desk.claude().session(id?)?;
    (!matches!(s.status, SessionStatus::Closed | SessionStatus::Error)).then_some(s)
}

/// Настройка сессии проекта для доски: базовая (папки, MCP прода, изоляция) без строк чата.
fn base_setup(desk: &Desk, ctx: &ProjectCtx) -> anyhow::Result<crate::claude_api::SessionSetup> {
    let mut setup = crate::app::session_setup(desk, &ctx.id).map_err(|e| anyhow!("{}", e.message()))?;
    setup.append = setup
        .append
        .lines()
        .filter(|l| !l.starts_with(prompts::CHAT_BOARD_PREFIX) && *l != crate::projects::INTAKE)
        .collect::<Vec<_>>()
        .join("\n");
    setup.allowed_tools.retain(|t| !t.starts_with("mcp__slvs__"));
    setup.allowed_tools.push(SLVS_TOOLS.into());
    // Сервер `slvs` здесь — MCP доски (show_image и share_file в нём тоже), не чат проекта.
    let chat = desk.board.data_dir().join("board-mcp").join(format!("{}-chat.json", crate::uploads::safe_segment(&ctx.id)));
    setup.mcp_configs.retain(|f| std::path::Path::new(f) != chat);
    Ok(setup)
}

fn safe(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// Доска изменилась: событие для фронта.
pub fn changed(desk: &Desk, pid: &str) {
    desk.bus.emit(crate::types::DeskEvent::BoardChanged { project: pid.to_string(), connected: true });
}

