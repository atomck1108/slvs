//! Точки расширения сборки: публичный набор (этот файл) или сборка владельца (`src/private`, в
//! публичный архив не входит; выбор — `build.rs`, `cfg(slvs_private)`).

use serde_json::Value;

/// Запись файла сессий до разбора (старые форматы).
pub fn upgrade_session(v: Value) -> Value {
    v
}

/// Адрес панели для задачи сессии вместо `#/p/<проект>[/t/<задача>]`.
pub fn task_link(_project: &str, _task: Option<&str>) -> Option<String> {
    None
}

/// Служебные блоки сообщения сверх плана и передачи дел (`injected.rs`): (начало, конец).
pub mod injected {
    pub const BLOCKS: &[(&str, &str)] = &[];
}
