//! Правила репозитория для коммитов, веток и PR/MR — у каждого репозитория проекта свои.
//!
//! Панель сама находит правила в файлах репозитория (CLAUDE.md, CLAUDE.local.md, AGENTS.md,
//! CONTRIBUTING.md, `.cursor/rules`, `.claude/skills/*/SKILL.md`, `.claude/commands`, commitlint,
//! husky `commit-msg`, `.gitmessage`, шаблон PR/MR) и следует им сама: сообщения своих слияний,
//! имя ветки задачи, заголовок и текст PR/MR. Агентам задач правила уходят коротким блоком в
//! сообщении фаз Running и Review (всем моделям, не в системный промпт), а ворота качества перед
//! слиянием проверяют коммиты ветки задачи (`base..HEAD` без слияний).
//!
//! Ключи записи проекта (все на лету):
//! - `conventions` (владелец): `{ "gate": true|false (нет — включены, если правила есть),
//!   "project": { поля }, "repos": { "<репозиторий>": { поля, "off": true — не брать найденное } } }`;
//! - `rulesState` (пишет панель и куратор, `rules_review.rs`): `{ "curator": { "<репозиторий>": { поля } },
//!   "curatorSkills": {…}, "reviewed": {…}, "pending": {…} }`.
//!
//! Поле действует по старшинству: владелец у репозитория → куратор → найдено в репозитории →
//! владелец у проекта (общие умолчания) → выведено из стиля. Нет правил — всё как раньше.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use axum::extract::{Path as AxPath, Query, State};
use axum::response::{IntoResponse, Response as HttpResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::config::GitPolicy;
use crate::Desk;

use super::store::Task;
use super::{gitops, ProjectCtx};

mod api;
mod check;
mod effective;
mod files;
mod model;
mod render;
mod scan;

pub use api::{routes, view};
pub use check::{bad_commits, check_message, gate_check, gate_on, note_for, on_review_ask, phase_note, published, return_text, rules_text, Bad};
pub use effective::{effective, effective_with};
pub use files::{discover, fingerprint, rule_files, signature};
pub use model::{Discovered, Eff, Rules, Sourced, FIELDS, LIVE_KEY, ORIGIN_CURATOR, ORIGIN_DERIVED, ORIGIN_FOUND, ORIGIN_OWNER, ORIGIN_PROJECT, STATE_KEY};
pub use render::{branch_for, for_task, merge_message, panel_commit, pr_text, redmine_of, render, sync_message, task_repo};

use files::is_rules_name;
use model::{empty, list_of, CONVENTIONAL_TYPES, MAX_FILE, MAX_NOTES};
use render::{clip_subject, entry_of, trailer_key, with_trailers};
#[cfg(test)]
use render::message;
use scan::{re, scan_repo};

#[cfg(test)]
mod tests;
