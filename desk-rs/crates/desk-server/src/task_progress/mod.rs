//! Примерный прогресс задач доски: две шкалы на карточке.
//!
//! «По шагам» — из того, что видно со стороны:
//! 1. список задач агента Claude Code: `TaskCreate`/`TaskUpdate` (Claude Code 2.1+, файлы
//!    `~/.claude/tasks/<сессия>/<id>.json`) или старый `TodoWrite` — в транскрипте
//!    `~/.claude/projects/<папка worktree>/<сессия>.jsonl`;
//! 2. план без списка задач: `ExitPlanMode` в транскрипте или `.agtx/plan.md` в worktree;
//! 3. фаза задачи (backlog → planning → running → review → done) как грубая шкала.
//!
//! «Оценка агента» — строка `ПРОГРЕСС: 60% — что сделано и что осталось` (или `PROGRESS: 60%`)
//! в ответе агента; берётся последняя вне блоков кода.
//!
//! Транскрипты читаются с хвоста и дальше только дописанное (кэш по пути, размеру и mtime),
//! считается всё в фоне раз в ~10 с (`work_sync::spawn_disk_progress`), доска берёт готовое.

mod cache;
mod compute;
mod parse;
mod paths;
mod tracker;
mod transcript;

pub use cache::read_task_dir;
pub use compute::{compute, stage_range, AgentView, TaskSnap};
pub use parse::{parse_marker, plan_steps};
pub use paths::{claude_config_dir, encode_project_dir, find_project_dir, latest_transcript};
pub use tracker::ProgressTracker;
pub use transcript::{LastTurn, Marker, TranscriptState};

use serde::{Deserialize, Serialize};

/// Просьба к агенту оценивать себя. Коротко, чтобы не сбивать с задачи.
pub const SELF_ESTIMATE_INSTRUCTION: &str =
    "From time to time, after a notable step, write on a separate line: ПРОГРЕСС: N% — briefly what is done and what is left.";
/// По этой части транскрипт узнаёт, что агент инструкцию уже видел.
const INSTRUCTION_KEY: &str = "ПРОГРЕСС: N%";
/// Первое чтение большого транскрипта — только хвост.
const TAIL_BYTES: u64 = 4 * 1024 * 1024;
/// Самооценка устарела, если агент работает, а новой нет столько времени.
const SELF_STALE_SECS: i64 = 20 * 60;
/// После стольких секунд тишины агент «простаивает».
const IDLE_SECS: i64 = 5 * 60;
/// Вызов инструмента без результата дольше — уже не работа (как `TOOL_ACTIVE` полосы зависания в вебе):
/// с запасом больше лимита Bash Claude Code (10 мин).
const TOOL_ACTIVE_SECS: i64 = 30 * 60;

// ---------- то, что уходит во фронт ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressItem {
    pub text: String,
    /// `pending` | `in_progress` | `completed`.
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfEstimate {
    pub percent: u8,
    pub note: Option<String>,
    /// Когда агент это написал (время записи транскрипта).
    pub at: String,
    pub age_secs: i64,
    /// Старше 20 минут, а агент всё ещё работает.
    pub stale: bool,
    /// Агент понизил оценку (было `previous`).
    pub lowered: bool,
    pub previous: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskProgress {
    /// 0–100, не убывает, пока список задач агента тот же.
    pub percent: u8,
    /// Фаза agtx: backlog | planning | running | review | done.
    pub stage: String,
    /// «3/7», если есть список задач или план с отметками.
    pub step: Option<String>,
    /// Текущий пункт (`in_progress`).
    pub current: Option<String>,
    /// thinking | tool | waiting | blocked | idle | exited | done | unknown.
    pub activity: String,
    pub activity_label: String,
    /// Секунд с последней записи агента.
    pub idle_secs: Option<i64>,
    pub updated_at: String,
    /// todos | plan | phase.
    pub source: String,
    /// Только фаза: шкала «примерно».
    pub approximate: bool,
    pub items: Vec<ProgressItem>,
    pub self_estimate: Option<SelfEstimate>,
}

// Имена, которые тесты берут через `use super::*` (как до разбиения на подмодули).
#[cfg(test)]
use {
    cache::CachedTranscript,
    chrono::{DateTime, Utc},
    serde_json::Value,
    tracker::TaskMemory,
};

#[cfg(test)]
mod tests;
