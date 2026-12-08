//! Точки расширения сборки: публичный набор (этот файл) или сборка владельца (`src/private`, в
//! публичный архив не входит; выбор — `build.rs`, `cfg(slvs_private)`).

/// Перед записью ярлыка автозапуска в `dir`.
#[cfg(not(target_os = "macos"))]
pub fn autostart_cleanup(_dir: &std::path::Path) {}

use tauri::menu::CheckMenuItem;
use tauri::{AppHandle, Wry};

/// Команды страницы сверх общих (`main.rs`; имена — и в `build.rs`, файл `src/private/commands.txt`).
pub fn handler() -> impl Fn(tauri::ipc::Invoke<Wry>) -> bool + Send + Sync + 'static {
    |_| false
}

/// Команда из [`handler`].
pub fn has_command(_name: &str) -> bool {
    false
}

/// Состояние окон сборки в приложении.
pub fn manage(app: tauri::Builder<Wry>) -> tauri::Builder<Wry> {
    app
}

/// Окна сборки, открытые при прошлом выходе.
pub fn restore(_app: &AppHandle) {}

/// Событие окна сборки; `true` — обработано (окно не главное).
pub fn on_window_event(_window: &tauri::Window, _event: &tauri::WindowEvent) -> bool {
    false
}

/// Выход из приложения.
pub fn on_exit(_app: &AppHandle) {}

/// Пункты трея сборки (галочки) и их щелчок (`true` — пункт сборки).
pub fn tray_items(_app: &AppHandle) -> tauri::Result<Vec<CheckMenuItem<Wry>>> {
    Ok(Vec::new())
}

pub fn tray_event(_app: &AppHandle, _id: &str) -> bool {
    false
}
