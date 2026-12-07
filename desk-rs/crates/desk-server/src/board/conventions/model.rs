use super::*;

/// Настройки владельца.
pub const LIVE_KEY: &str = "conventions";
/// Состояние, которое пишут панель и куратор.
pub const STATE_KEY: &str = "rulesState";

/// Поля правил (имена — те же в настройках, в API и у `set_repo_rules`).
pub const FIELDS: [&str; 14] = [
    "commitStyle",
    "commitPattern",
    "commitExample",
    "commitTypes",
    "language",
    "subjectMax",
    "trailers",
    "mergeTemplate",
    "syncTemplate",
    "branchTemplate",
    "branchPattern",
    "prTitleTemplate",
    "prBodyTemplate",
    "notes",
];

/// Поля, которые проверяют ворота.
const CHECKED: [&str; 3] = ["commitPattern", "subjectMax", "trailers"];
pub(super) const CONVENTIONAL_TYPES: [&str; 11] = ["feat", "fix", "docs", "style", "refactor", "perf", "test", "build", "ci", "chore", "revert"];
pub(super) const MAX_NOTES: usize = 10;
pub(super) const MAX_FILE: u64 = 256 * 1024;

pub const ORIGIN_OWNER: &str = "владелец";
pub const ORIGIN_CURATOR: &str = "куратор";
pub const ORIGIN_FOUND: &str = "найдено";
pub const ORIGIN_PROJECT: &str = "проект";
pub const ORIGIN_DERIVED: &str = "по правилам";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sourced {
    pub value: Value,
    /// Файл (и строка), откуда правило.
    pub source: String,
}

/// Что найдено в одном репозитории.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Discovered {
    pub rules: BTreeMap<String, Sourced>,
    /// Файлы-источники (относительные пути), просмотренные при поиске.
    pub files: Vec<String>,
}

/// Действующее значение поля и откуда оно.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Eff {
    pub value: Value,
    /// [`ORIGIN_OWNER`] / [`ORIGIN_CURATOR`] / [`ORIGIN_FOUND`] / [`ORIGIN_PROJECT`] / [`ORIGIN_DERIVED`].
    pub origin: String,
    pub source: String,
}

/// Действующие правила репозитория.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Rules {
    pub repo: String,
    pub fields: BTreeMap<String, Eff>,
    /// Правила вообще есть (найдены или заданы); нет — панель ведёт себя как раньше.
    pub any: bool,
    /// Ворота «коммиты по правилам» включены.
    pub gate: bool,
    /// Ворота заданы владельцем явно.
    pub gate_set: bool,
}

impl Rules {
    pub fn str(&self, k: &str) -> Option<&str> {
        self.fields.get(k).and_then(|e| e.value.as_str()).map(str::trim).filter(|s| !s.is_empty())
    }
    pub fn num(&self, k: &str) -> Option<u64> {
        self.fields.get(k).and_then(|e| e.value.as_u64().or_else(|| e.value.as_str().and_then(|s| s.trim().parse().ok()))).filter(|n| *n > 0)
    }
    pub fn list(&self, k: &str) -> Vec<String> {
        self.fields.get(k).map(|e| list_of(&e.value)).unwrap_or_default()
    }
    pub fn pattern(&self) -> Option<Regex> {
        self.str("commitPattern").and_then(|p| Regex::new(p).ok())
    }
    /// Есть что проверять у коммитов.
    pub fn checkable(&self) -> bool {
        CHECKED.iter().any(|k| self.fields.contains_key(*k))
    }
}

pub(super) fn list_of(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
        Value::String(s) => s.split([',', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
        _ => vec![],
    }
}

/// Пустое значение поля — «не задано» (наследуется).
pub(super) fn empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Number(n) => n.as_u64() == Some(0),
        _ => false,
    }
}
