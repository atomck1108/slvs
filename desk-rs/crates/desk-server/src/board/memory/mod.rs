//! Память куратора и агентов задач: то, что переживает смену модели, сжатие контекста,
//! перезапуск и «Очистить историю».
//!
//! - **План** — главный объект: направления работы самого агента (не доска!) со статусами
//!   ✓ сделано / ● сейчас / ○ дальше / ⏸ отложено. Он кладётся блоком «[ТВОЙ ПЛАН — приоритет]» в
//!   начало КАЖДОГО сообщения куратору и агенту задачи (вместе с правилом: новое сообщение — ответ,
//!   новый пункт плана или смена направления), поэтому модель не бросается за первым сообщением и
//!   не забывает, что делала. В плане — направления уровня задачи или вехи, не команды; мелкие шаги
//!   агент ведёт в TodoWrite. Куратор ≤ 7 активных пунктов, агент задачи ≤ 5.
//! - **Состояние** — записки (`curator-state.md`, у задачи `tasks/<id>/state.md`): цель владельца,
//!   решения, что ждём, следующий шаг, факты и пути, журнал доски (его дописывает панель).
//! - **Передача дел** — после любого разрыва (смена модели, перезапуск CLI, сжатие, новый разговор)
//!   следующий ход начинается с блока «[S.L.V.S. — передача дел]»: состояние, доска сейчас,
//!   неотвеченные сообщения владельца. Один раз на разрыв.
//! - **Снимок** — если агент сам не обновлял план или состояние N ходов (или перед плановым
//!   разрывом), дешёвый вызов модели через CLIProxy освежает состояние по последним ходам.
//! - **Сжатие** — записки сверх бюджета ([`SECTION_BUDGET`], [`STATE_BUDGET`]) или ожидаемая задача
//!   ушла в Done: модель видит записки целиком и доску, выкидывает устаревшее; вычищенное — в архив
//!   рядом (`curator-state-archive.md`, у задачи `state-archive.md`). Раздел о хозяине не трогается.
//!
//! Файлы: `DATA_DIR/projects/<проект>/curator-memory.json` (план и служебное), `curator-state.md`;
//! у задачи — `DATA_DIR/projects/<проект>/tasks/<id>/memory.json` и `state.md`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub use desk_claude::injected::{HANDOFF_CLOSE, HANDOFF_OPEN, PLAN_CLOSE, PLAN_OPEN};

use crate::claude_api::{ChatItem, OutgoingMessage, SessionEvent, SessionState};
use crate::Desk;

use super::store;

/// Активных пунктов плана (не сделанных и не снятых) у куратора и у агента задачи.
pub const CURATOR_CAP: usize = 7;
pub const TASK_CAP: usize = 5;
/// Обычный чат проекта (`chat_plan.rs`): как у куратора.
pub const CHAT_CAP: usize = 7;
/// Сделанных пунктов в файле не больше стольких (старые уходят из плана совсем).
const DONE_KEEP: usize = 20;
/// Строк в журнале доски.
const JOURNAL_LINES: usize = 30;
/// Сообщений владельца в памяти.
const OWNER_KEEP: usize = 4;
/// Бюджет записок (символов, без журнала доски и раздела о хозяине): раздел — и столько же от него
/// в передачу дел и во вход снимка; сверх раздела или всего — сжатие (`compact.rs`).
pub const SECTION_BUDGET: usize = 1200;
pub const STATE_BUDGET: usize = 6000;
/// Архив записок (вычищенное сжатием, записки задачи после Done): самые старые записи уходят.
pub const ARCHIVE_MAX: usize = 20_000;

/// Правило про новые сообщения: в каждом блоке плана и в промптах.
pub const CLASSIFY_RULE: &str = "New message below. First decide what it is: (a) an answer or a quick question — answer and return to the current item; (b) new work — plan_insert (after the current item by default; earlier only if the owner said «срочно» or «сейчас») or add it to a fitting item (plan_update); (c) a change of direction — rewrite the plan (plan_set) and tell the owner plainly what was dropped. Never silently abandon the current item. Small steps go to TodoWrite, not the plan.";

/// Правила плана для промптов куратора и агента задачи.
pub fn plan_rules(cap: usize) -> String {
    format!(
        "\nYOUR PLAN (tools mcp__slvs__: plan_get, plan_set, plan_update, plan_step, plan_insert) is your agenda, separate from the task board. The panel puts it at the start of every message as a «{PLAN_OPEN}» block: stick to it and do not jump to whatever is written first.\n\
The plan holds task- or milestone-level work directions, at most {cap} active: «Починить зависание доски на сортировке», «Довести PR #350 до слияния», «Разобрать жалобу на ветки релиза». Do not put trivial actions in the plan («запустить cargo test», «прочитать файл», «сделать коммит») — keep them in TodoWrite.\n\
Gather similar work into one item and update it as you go: «Выполнить последовательно задачи #1 #2 #3 #5» → plan_update(id, text: \"Выполнить последовательно задачи #1 ✓ #2 ● #3 ○ #5 ○\"), not an item per task (the panel updates the #N marks from the board itself).\n\
Mark items: plan_step(id, doing|done|waiting|paused|dropped, note); waiting — the item waits for the owner or an agent (note says what for). A done item leaves the plan for «Сделано» at once and takes no slot: close what is finished (done) or unneeded (dropped) and add new ones. {CLASSIFY_RULE}\n\
STATE (get_state, update_state(section, content)) — your notes: the owner's goal, decisions and agreements, what we wait for, next step, important facts and paths. Update them after every significant step: after a model switch or context compaction it is still you who continues from the plan and state."
    )
}

mod plan;
mod files;
mod handoff;
mod checkpoint;
mod compact;
mod events;
mod tools;
mod routes;

pub use plan::*;
pub use files::*;
pub use handoff::*;
pub use checkpoint::*;
pub use compact::*;
pub use events::*;
pub use tools::*;
pub use routes::*;
