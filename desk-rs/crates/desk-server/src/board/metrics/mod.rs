//! Метрики задач доски: токены и стоимость по фазам и моделям, время работы и ожидания,
//! возвраты на доработку, перезапуски, смены модели, итог задачи, строки диффа; пробуждения куратора.
//!
//! Журнал событий — `DATA_DIR/metrics/<проект>.jsonl`, только дописывается (переживает перезапуск
//! панели). События берутся из того, что уже есть:
//! - ход сессии (`ClaudeHost::turn_usage` → [`on_turn`]): токены, оценка стоимости Claude Code, длительность;
//! - запись доски (`Board::update` → [`changes`]): этап и статус фазы задачи (отсюда время по фазам
//!   и ожидания разрешений куратора и владельца), смена модели и переход на запасную, перезапуск и
//!   подъём после сбоя, «Стоп», Done;
//! - точечные вызовы: ревью «не готово» и слияние не прошло (`engine/`), ожидание в `ask_curator`
//!   (`mcp.rs`), пробуждения куратора (`autopilot.rs`, `session.rs`).
//!
//! Другие модули читают сводки через [`Metrics::model_stats`] (маршрутизатор моделей: успех и средняя
//! стоимость по модели, виду задачи и фазе), [`Metrics::task_stats`] и [`Metrics::project_stats`].
//! Проверки проекта и независимое ревью отмечают возвраты [`Metrics::ret`] с [`RET_CHECK`] и [`RET_REVIEW`],
//! вид задачи для маршрутизатора — [`Metrics::set_kind`].

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::extract::{Path as AxPath, Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use super::store::{BoardFile, Task};
use crate::app::{ApiError, AppState};
use crate::util::now_millis;

pub const HOUR_MS: i64 = 3_600_000;
pub const DAY_MS: i64 = 86_400_000;

/// Этап хода независимого ревьюера ворот (`quality/`): его сессия — не сессия задачи.
pub const PHASE_GATE: &str = "gate";
/// Этап в разбивке трат: ходы `running` после первого возврата на доработку.
pub const PHASE_REWORK: &str = "rework";

/// Возврат: ревью самого агента сказало «ИТОГ: не готово».
pub const RET_SELF_REVIEW: &str = "selfReview";
/// Возврат: проверки проекта (сборка, тесты) не прошли.
pub const RET_CHECK: &str = "check";
/// Возврат: независимое ревью отклонило.
pub const RET_REVIEW: &str = "review";
/// Возврат: слияние не прошло (конфликт, незакоммиченное).
pub const RET_MERGE: &str = "merge";

/// Пробуждения куратора: по плану (активный режим), событием доски, сообщением владельца.
pub const WAKE_AUTO: &str = "auto";
pub const WAKE_EVENT: &str = "event";
pub const WAKE_OWNER: &str = "owner";

/// Файл журнала больше — при загрузке выбрасываются события старше [`KEEP_DAYS`].
const COMPACT_BYTES: u64 = 16 * 1024 * 1024;
pub const KEEP_DAYS: i64 = 120;

/// Ключ журнала трат вне доски: `other/<проект>` → `metrics/other/<проект>.jsonl`.
pub const OTHER: &str = "other/";
/// Этап хода вне доски: чат панели (сессия Claude не задачи, не куратора и не ревьюера ворот).
pub const PHASE_CHAT: &str = "chat";
/// Этап хода вне доски: служебный вызов модели через CLIProxy без своей метки.
pub const PHASE_SERVICE: &str = "service";
/// Проект трат без своего проекта (служебные вызовы вне проекта).
pub const APP_PID: &str = "_app";

mod aggregates;
mod events;
mod fold;
mod routes;
mod stats;
mod store;
mod turn;

pub use aggregates::*;
pub use events::*;
pub use fold::*;
pub use routes::*;
pub use stats::*;
pub use store::*;
pub use turn::*;

#[cfg(test)]
#[path = "../metrics_tests.rs"]
mod tests;