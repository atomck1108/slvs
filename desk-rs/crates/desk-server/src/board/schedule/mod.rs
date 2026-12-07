//! Планирование очереди своей доски: что запускать следующим и где ждать.
//!
//! - **Пересечения файлов.** Пути задачи оцениваются по плану (`touches` в `plan_set` или строка
//!   «touches: …» в ответе Planning), по описанию; идущие задачи держат только объявленные `touches`
//!   и настоящий дифф ветки
//!   (`git diff --name-only` и незакоммиченное). Задачу, чьи пути пересекаются с задачей в Running
//!   или Review, очередь не запускает в Running: она ждёт с видимой причиной «ждёт #N: пересекаются
//!   файлы a/b» и стартует, когда та вольётся. Ждёт дольше `maxWaitMinutes` — запускается всё равно
//!   с предупреждением (конфликты разрешит синхронизация с базой перед слиянием, `quality/`).
//! - **Размер задачи** (S/M/L) — `Task::size` (`budget.rs`: куратор, владелец, «РАЗМЕР:» из Planning);
//!   пока его нет — оценка панели (`TaskSched::size_est`).
//!   Размер из `skipPlanningFor` идёт сразу в Running с короткой инструкцией «план на ходу»;
//!   критерии готовности и ворота качества остаются.
//! - **Предпланирование.** Пока места Running заняты, ждущие Planning задачи (зависимости готовы,
//!   не заморожены) планируют в отдельных слотах (`prePlanSlots`) сверх `maxParallel`: Planning
//!   только читает. Дальше задача ждёт «план готов, ждёт слота». Только при бюджете, доступной
//!   модели и не на паузе куратора.
//!
//! Настройки — у проекта (`scheduling` в записи `projects.json`), читаются на лету:
//! ```json
//! "scheduling": { "avoidOverlap": true, "overlapStrictness": "file", "maxWaitMinutes": 120,
//!                 "skipPlanningFor": ["S"], "prePlanSlots": 1 }
//! ```

mod config;
mod files;
mod gate;
mod paths;
mod queue;
mod size;
mod view;

pub use config::*;
pub use files::*;
pub use gate::*;
pub use paths::*;
pub use queue::*;
pub use size::*;
pub use view::*;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::Desk;

use super::store::{self, BoardFile, Task};
use super::{gitops, Caller, Role};
use super::{engine, memory, project_ctx, quality, session, tuning};

/// Ключ настроек в записи проекта (действует на лету — правка не требует перезапуска).
pub const LIVE_KEY: &str = "scheduling";
/// Причина ожидания предпланированной задачи.
pub const PLAN_READY: &str = "план готов, ждёт слота";
/// В тестах предпланирование по умолчанию выключено: старые тесты очереди ждут прежнего поведения.
const DEFAULT_PREPLAN: usize = if cfg!(test) { 0 } else { 1 };
const DEFAULT_MAX_WAIT_MIN: u64 = 120;
/// Список файлов репозитория обновляется не чаще.
const FILES_TTL: Duration = Duration::from_secs(60);
/// Путей у задачи (шаблонов из плана) — не больше.
const MAX_PATHS: usize = 60;

#[cfg(test)]
mod tests;
