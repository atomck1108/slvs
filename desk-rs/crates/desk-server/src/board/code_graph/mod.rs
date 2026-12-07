//! «Граф кода»: индекс символов репозитория без LLM и без внешних программ.
//!
//! Агенту нужен код по имени символа, а не grep и чтение файлов целиком. Индекс строится эвристиками
//! по строкам (без tree-sitter): Rust, TypeScript/JavaScript, GDScript, Python, C/C++, Go — функции,
//! методы, типы, модули/классы, константы, с диапазоном строк и сигнатурой. Поверх него три запроса:
//! * [`find_symbol`] — где определено (`файл:строки`, сигнатура);
//! * [`symbol_context`] — определение целиком в пределах бюджета токенов, кто ссылается (с
//!   объемлющей функцией) и что из индекса использует тело;
//! * [`file_outline`] — оглавление файла вместо чтения целиком.
//!
//! Индекс живёт в памяти по корню (папка репозитория или worktree задачи) и обновляется
//! инкрементально: перед запросом сверяются `git ls-files` и (mtime, размер), перечитываются только
//! изменившиеся файлы. Код из фоновых потоков: сцену и общее состояние доски не трогает.

mod context;
mod index;
mod parse;
mod query;

pub use context::symbol_context;
pub use index::{cached_stats, index, FileIdx, Stats};
pub use parse::parse;
pub use query::{file_outline, find_symbol, Root};

use serde::Serialize;

/// Файлы больше этого не разбираются (сгенерированное, бандлы).
const MAX_FILE: u64 = 512 * 1024;
const MAX_FILES: usize = 30_000;
/// Сколько корней держать в памяти (worktree задач приходят и уходят).
const MAX_ROOTS: usize = 24;
/// ~символов на токен (код с кириллицей в комментариях — с запасом).
const CHARS_PER_TOKEN: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Ts,
    Gd,
    Py,
    C,
    Go,
}

impl Lang {
    pub fn of(path: &str) -> Option<Lang> {
        let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
        Some(match ext.as_str() {
            "rs" => Lang::Rust,
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => Lang::Ts,
            "gd" => Lang::Gd,
            "py" => Lang::Py,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => Lang::C,
            "go" => Lang::Go,
            _ => return None,
        })
    }
    fn indent_based(self) -> bool {
        matches!(self, Lang::Gd | Lang::Py)
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Sym {
    pub name: String,
    pub kind: &'static str,
    /// Строки 1-based, включительно.
    pub line: u32,
    pub end: u32,
    pub sig: String,
    /// Объемлющий тип/модуль/класс (`impl Foo` → `Foo`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

impl Sym {
    pub fn qual(&self) -> String {
        match &self.parent {
            Some(p) => format!("{p}::{}", self.name),
            None => self.name.clone(),
        }
    }
    fn callable(&self) -> bool {
        matches!(self.kind, "fn" | "method" | "func")
    }
}

const CONTAINERS: [&str; 6] = ["impl", "trait", "mod", "class", "namespace", "interface"];

/// Токены текста (оценка, как у описаний инструментов).
pub fn tokens(text: &str) -> usize {
    text.len().div_ceil(CHARS_PER_TOKEN)
}
