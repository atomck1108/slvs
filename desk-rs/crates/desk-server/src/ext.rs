//! Точки расширения сборки: публичный набор (этот файл) или сборка владельца (`src/private`, в
//! публичный архив не входит; выбор — `build.rs`, `cfg(slvs_private)`). Общий код зовёт только то,
//! что здесь объявлено; в публичном наборе это имена по умолчанию и пустые поля и действия.

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::app::AppState;
use crate::cliproxy_admin::core::Ctx;
use crate::board::actions::Who;
use crate::board::memory::{Agent, Plan};
use crate::board::store::Task;
use crate::types::RedmineIssue;
use crate::Desk;

/// id главного проекта (см. [`crate::projects::MAIN_PROJECT`]) и его имя по умолчанию.
pub const MAIN_PROJECT: &str = "main";
pub const MAIN_PROJECT_NAME: &str = "Основной проект";
/// Ключ конфига прежней доски agtx по задачам Redmine (`<ключ>.agtx`).
pub const BOARD_KEY: &str = "redmineBoard";
/// Начало id проекта доски задач Redmine (`redmine_board.rs`).
pub const REDMINE_PREFIX: &str = "redmine~";
/// MCP прода: префикс переменных env-файла, обёртка запуска, имена серверов, пометка импорта.
pub const PROD_ENV: &str = "PROD_";
pub const PROD_RUN_SCRIPT: &str = "prod-mcp-run.sh";
pub const PROD_SERVER_PREFIX: &str = "prod";
pub const MANAGED_IMPORT: &str = "prod-import";
/// Слова сервера прода сверх общих (`prod_mcp/scan.rs`).
pub const PROD_WORDS: &[&str] = &[];
/// Имя файлов MCP прода проекта вместо `<id>-prod`.
pub fn prod_prefix(_pid: &str) -> Option<String> {
    None
}

/// Строка промпта куратора перед критериями готовности (пусто или с `\n` в конце).
pub const CURATOR_ESTIMATE: &str = "";
/// Пояснение к размеру S/M/L в промпте Planning.
pub const SIZE_HINT: &str = "(S — a small edit in 1–2 files, M — changes across several files, L — a large piece of work)";
/// Ключи записи проекта, которые панель меняет сама (`project_store/runtime.rs`).
pub const LIVE_KEYS: &[&str] = &[];
/// Инструменты Redmine сверх `redmine_actions::TOOLS`.
pub const TOOLS: &[&str] = &[];

/// Папка данных `<appData>/slvs` при первом обращении.
pub fn prepare_data_dir(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
}

/// HTTP-адреса сборки.
pub fn routes() -> axum::Router<AppState> {
    axum::Router::new()
}

/// Поля задачи доски.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskExt {}

impl TaskExt {
    /// Задачу заводит `source` (`owner`, `curator`).
    pub fn created_by(self, _source: &str) -> TaskExt {
        self
    }
}

/// Поля задачи из аргументов `create_task`.
pub fn new_task(_a: &Value, _source: &str) -> TaskExt {
    TaskExt::default()
}

/// Задача заведена.
pub fn task_created(_desk: &Arc<Desk>, _pid: &str, _task: &Task) {}

/// Абзац сообщения фазы.
pub async fn phase_note(_desk: &Arc<Desk>, _pid: &str, _id: &str, _phase: &str) -> Option<String> {
    None
}

/// Инструменты куратора и плана: дополнить схемы.
pub fn curator_tools(_tools: &mut Vec<Value>) {}
pub fn memory_tools(_tools: &mut Vec<Value>) {}
pub fn redmine_tools(_tools: &mut Vec<Value>) {}

/// Инструмент Redmine из [`TOOLS`].
pub async fn redmine_tool(_desk: &Arc<Desk>, _pid: &str, name: &str, _a: &Value, _who: Who) -> anyhow::Result<Value> {
    anyhow::bail!("Инструмент {name} недоступен этой сессии")
}

/// Поля пункта плана.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StepExt {}

pub fn step_ext(_args: &Map<String, Value>) -> StepExt {
    StepExt::default()
}

pub fn merge_step(_step: &mut StepExt, _new: &StepExt) {}

/// Хвост строки пункта в блоке плана.
pub fn step_suffix(_step: &StepExt) -> String {
    String::new()
}

/// План поменялся (ответ инструмента плана) и вид плана в панели.
pub fn plan_changed(_desk: &Arc<Desk>, _pid: &str, _agent: &Agent, _plan: &Plan, _out: &mut Value) {}
pub fn plan_view(_desk: &Desk, _pid: &str, _agent: &Agent, _plan: &Plan, _out: &mut Value) {}

/// Поля задачи Redmine: из ответа Redmine и для панели.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RawIssueExt {}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IssueExt {}

pub fn issue_ext(_raw: &RawIssueExt) -> IssueExt {
    IssueExt::default()
}

/// Строка о задаче Redmine в справке агенту.
pub fn time_line(_issue: &RedmineIssue) -> Option<String> {
    None
}

/// Поля новой задачи Redmine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NewIssueExt {}

pub fn new_issue_ext(_a: &Value) -> anyhow::Result<NewIssueExt> {
    Ok(NewIssueExt::default())
}

pub fn new_issue_payload(_ext: &NewIssueExt, _issue: &mut Value) {}

/// Поля записи метрик о действии в Redmine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RedmineEvExt {}

/// Карточки владельцу сверх статуса и новой задачи.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum DraftExt {}

pub async fn decide_draft(_desk: &Arc<Desk>, _pid: &str, d: DraftExt) -> anyhow::Result<Value> {
    match d {}
}

/// Модули сборки на верхнем уровне крейта (`lib.rs`: `pub use ext::parts::*`).
pub mod parts {}

/// События панели сборки (`DeskEvent::Ext`): JSON со своим полем `type`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ExtEvent {}

/// Режимы установщика без окна сверх `--setup` (`tools_setup::cli`): (аргумент, файл журнала).
pub const SETUP_MODES: &[(&str, &str)] = &[];

/// Режим из [`SETUP_MODES`].
pub async fn setup_mode(mode: &str, _ctx: &Ctx, _log: &(dyn Fn(String) + Sync)) -> anyhow::Result<()> {
    anyhow::bail!("Нет режима {mode}")
}

/// Владелец написал куратору.
pub fn owner_spoke(_desk: &Desk) {}

/// Раздел записок куратора, который ведёт сборка: (ключ, заголовок). Его владелец читает в панели,
/// агентам задач и в передаче дел он не идёт.
pub const NOTES: Option<(&str, &str)> = None;

/// Пояснение к разделу [`NOTES`] в описании `update_state` (пусто или с пробелом в начале).
pub const NOTES_HINT: &str = "";

/// Имя раздела `update_state` — раздел [`NOTES`].
pub fn is_notes(_name: &str) -> bool {
    false
}

/// Новый текст раздела [`NOTES`] из прежнего и записи (`append` — дописать).
pub fn notes_merged(_old: &str, content: &str, _append: bool) -> Result<String, String> {
    Ok(content.trim().to_string())
}

/// Раздел [`NOTES`] записан.
pub fn notes_changed(_desk: &Desk) {}

/// Блок в сообщение куратору после плана.
pub fn curator_turn_block(_desk: &Desk, _pid: &str) -> Option<String> {
    None
}

/// Стиль общения владельца в промпте куратора: (стиль для чата, добавка к промпту).
pub fn curator_style(_desk: &Desk, style: &str) -> (String, String) {
    (style.to_string(), String::new())
}

/// Ход куратора: готовые ответы (каждый один раз) и конец хода.
#[derive(Default)]
pub struct CuratorTurn {}

impl CuratorTurn {
    pub fn reply(&mut self, _desk: &Desk, _text: &str) {}
    pub fn end(&mut self, _desk: &Desk) {}
}

/// Ответ куратора для Telegram: без разметки сборки.
pub fn clean_reply(text: &str) -> String {
    text.to_string()
}
