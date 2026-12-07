//! План обычного чата проекта («ассистента»): чат задачи Redmine, задачи проекта или
//! общий чат проекта без своей доски. Тот же план, что у куратора и агента задачи (`memory.rs`,
//! `Agent::Chat`): инструменты `plan_*` и записи в MCP `slvs` чата, блок плана в начале хода,
//! панель «План» в чате и правки владельца. Ключ плана — проект и задача чата, поэтому новая
//! сессия той же задачи (или продолжение) видит тот же план. От своей доски не зависит.

use std::sync::Arc;

use crate::claude_api::{OutgoingMessage, SessionSetup, SessionState, SessionStatus, TaskFilter};
use crate::Desk;

use super::memory::{self, Agent};
use super::store;

/// Ключ плана общего чата проекта (без задачи).
pub const GENERAL: &str = "general";

/// Служебные сессии с ключом задачи — не чаты владельца: у них плана нет.
const NOT_CHAT: [&str; 3] = ["board:", "quality-review:", "llm-once:"];

/// Строка системного промпта чата с планом.
pub const PROMPT_LINE: &str = "Plan: keep work longer than a couple of turns in your plan (mcp__slvs__plan_set, plan_update, plan_step, plan_insert; notes — update_state), not in TodoWrite — the owner sees and edits the plan in the panel. The plan arrives at the start of each turn as a «[ТВОЙ ПЛАН» block; apply the owner's edits («убери пункт 3», «сначала второе») with the same plan_*. A question to the owner about an item — plan_update(status waiting, question). A quick question — just answer, no plan.";

/// Ключ плана чата по ключу задачи сессии; `None` — не обычный чат (куратор и чат проекта своей
/// доски, агент задачи, ревью, разовый вызов).
pub fn key_of(native: bool, task_key: Option<&str>) -> Option<String> {
    match task_key.map(str::trim) {
        None | Some("") => (!native).then(|| GENERAL.to_string()),
        Some(k) if NOT_CHAT.iter().any(|p| k.starts_with(p)) => None,
        Some(k) => Some(k.to_string()),
    }
}

/// Ключ задачи сессии по ключу плана (обратное `key_of`).
fn task_key(key: &str) -> Option<&str> {
    (key != GENERAL).then_some(key)
}

/// Живая сессия чата с этим ключом (последняя открытая).
pub fn session(desk: &Desk, pid: &str, key: &str) -> Option<SessionState> {
    desk.claude()
        .active_sessions(Some(pid), TaskFilter::Is(task_key(key)))
        .into_iter()
        .filter(|s| !matches!(s.status, SessionStatus::Closed | SessionStatus::Error))
        .filter(|s| Agent::of(desk, s) == Some(Agent::Chat(key.to_string())))
        .max_by(|a, b| a.created_at.cmp(&b.created_at))
}

/// Настройка сессии обычного чата: MCP `slvs` с токеном этого чата (видит свой план), инструменты
/// плана без запроса разрешения и строка промпта. Без памяти доски или не чат — ничего.
pub fn apply(desk: &Desk, pid: &str, task_key: Option<&str>, setup: &mut SessionSetup) {
    if !desk.config().board.memory.enabled {
        return;
    }
    let Some(key) = key_of(super::native(&desk.config(), pid), task_key) else { return };
    let project = desk.board.data_dir().join("board-mcp").join(format!("{}-chat.json", crate::uploads::safe_segment(pid)));
    if !setup.mcp_configs.iter().any(|f| std::path::Path::new(f) == project) {
        return;
    }
    match desk.board.chat_plan_mcp_config(&desk.config(), pid, &key) {
        Ok(file) => {
            setup.mcp_configs.retain(|f| std::path::Path::new(f) != project);
            setup.mcp_configs.push(file);
            setup.allowed_tools.extend(memory::TOOL_NAMES.map(|t| format!("mcp__slvs__{t}")));
            setup.append = if setup.append.is_empty() { PROMPT_LINE.to_string() } else { format!("{}\n{PROMPT_LINE}", setup.append) };
        }
        Err(e) => tracing::warn!("MCP slvs чата {pid} ({key}): {e:#}"),
    }
}

/// Ответ владельца на вопрос по пункту плана чата: в пункт (виден в блоке плана), и — если чат
/// открыт и свободен — сообщением в чат, как у куратора.
pub async fn answer(desk: &Arc<Desk>, pid: &str, key: &str, item: u32, text: &str) -> anyhow::Result<()> {
    let text = text.trim();
    if text.is_empty() {
        anyhow::bail!("Пустой ответ");
    }
    let agent = Agent::Chat(key.to_string());
    let step = memory::answer_item_for(desk, pid, &agent, item, text).ok_or_else(|| anyhow::anyhow!("Пункта [{item}] с вопросом нет"))?;
    if let Some(s) = session(desk, pid, key).filter(|s| s.status == SessionStatus::Idle) {
        let msg = OutgoingMessage {
            display_text: format!("Ответ на вопрос по пункту [{item}] «{}»: {text}", store::clip(&step.text, 80)),
            with_context: false,
            prompt: format!("[owner's answer to the question on item [{item}] «{}»] {text}\nApply it in item [{item}] (plan_update); do not abandon the current item.", step.text),
            images: vec![],
            attachments: vec![],
        };
        let msg = memory::prepare_for(desk, pid, &agent, msg);
        desk.claude().send(&s.id, msg).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    memory::notify_plan(desk, pid, &agent, &[format!("пункт {item}: ответ получен")]).await;
    Ok(())
}
