//! Точки расширения сборки: публичный набор (этот файл) или сборка владельца (`src/private`, в
//! публичный архив не входит; выбор — `build.rs`, `cfg(slvs_private)`).

/// Перед записью ярлыка автозапуска в `dir`.
#[cfg(not(target_os = "macos"))]
pub fn autostart_cleanup(_dir: &std::path::Path) {}
