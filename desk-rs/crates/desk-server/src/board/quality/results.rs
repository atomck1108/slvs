//! Результаты прогона ворот: проверка, ревью, последний прогон на карточке задачи.

use super::*;

// ---------- результат прогона ----------

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CheckResult {
    pub name: String,
    pub command: String,
    pub ok: bool,
    /// Не запускалась: в ветке нет файлов под `onlyIf`.
    pub skipped: bool,
    pub secs: f64,
    pub exit: Option<i32>,
    pub timed_out: bool,
    /// Хвост вывода (stdout и stderr вместе).
    pub tail: String,
    /// Упала, а перезапуск на том же коммите прошёл: считается прошедшей, но нестабильна.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub flaky: bool,
    /// Упала, потому что исчезла рабочая папка (worktree убрали или пересоздали, пока шла проверка):
    /// код задачи ни при чём, возвратом не считается.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cwd_lost: bool,
    /// Упала только на известных красных тестах (`knownRed`) — считается прошедшей; здесь их список.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub known_red: Vec<String>,
}

/// Следы исчезнувшей текущей папки в выводе проверки (node, sh/bash, getcwd).
const CWD_LOST_MARKS: [&str; 4] = ["uv_cwd", "process.cwd failed", "getcwd() failed", "error retrieving current directory"];

/// Проверка упала из-за исчезнувшей рабочей папки: worktree нет или вывод говорит, что текущей папки нет.
pub fn cwd_lost(wt: &Path, tail: &str) -> bool {
    !wt.is_dir() || CWD_LOST_MARKS.iter().any(|m| tail.contains(m))
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewResult {
    pub ok: bool,
    /// `none` | `minor` | `major` | `critical`.
    pub severity: String,
    pub problems: Vec<String>,
    pub model: Option<String>,
    /// Ревью не состоялось (ошибка, таймаут, лимит токенов, ответ не JSON): слияние не держит.
    pub note: Option<String>,
}

/// Последний прогон ворот: на странице задачи и в карточке.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QualityRun {
    pub at: String,
    /// `ok` | `conflict` | `fail` | `running`.
    pub status: String,
    pub presync: Option<String>,
    pub checks: Vec<CheckResult>,
    pub review: Option<ReviewResult>,
    /// Причины последних возвратов (до 5), для сводки куратору.
    pub reasons: Vec<String>,
}
