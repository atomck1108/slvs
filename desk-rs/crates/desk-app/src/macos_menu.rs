//! Меню приложения macOS.

use super::*;

/// Меню приложения macOS: без пункта «Правка» в WKWebView не работают ⌘C/⌘V/⌘A; ⌘Q — настоящий
/// выход (а не прятанье в строку меню), ⌘R — перезагрузка, ⌥⌘I — инспектор.
#[cfg(target_os = "macos")]
pub(super) fn mac_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    use tauri::menu::Submenu;
    let app_menu = Submenu::with_items(
        app,
        "S.L.V.S.",
        true,
        &[
            &PredefinedMenuItem::about(app, Some("О S.L.V.S."), None)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "mac_check_update", "Проверить обновления", true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, Some("Скрыть S.L.V.S."))?,
            &PredefinedMenuItem::hide_others(app, Some("Скрыть остальные"))?,
            &PredefinedMenuItem::show_all(app, Some("Показать все"))?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "mac_quit", "Завершить S.L.V.S.", true, Some("CmdOrCtrl+Q"))?,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        "Правка",
        true,
        &[
            &PredefinedMenuItem::undo(app, Some("Отменить"))?,
            &PredefinedMenuItem::redo(app, Some("Повторить"))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, Some("Вырезать"))?,
            &PredefinedMenuItem::copy(app, Some("Копировать"))?,
            &PredefinedMenuItem::paste(app, Some("Вставить"))?,
            &PredefinedMenuItem::select_all(app, Some("Выбрать всё"))?,
        ],
    )?;
    let view = Submenu::with_items(
        app,
        "Вид",
        true,
        &[
            &MenuItem::with_id(app, "mac_reload", "Перезагрузить", true, Some("CmdOrCtrl+R"))?,
            &MenuItem::with_id(app, "mac_devtools", "Инспектор", true, Some("Alt+CmdOrCtrl+I"))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::fullscreen(app, Some("Полный экран"))?,
        ],
    )?;
    let window = Submenu::with_items(
        app,
        "Окно",
        true,
        &[
            &PredefinedMenuItem::minimize(app, Some("Свернуть"))?,
            &PredefinedMenuItem::maximize(app, Some("Развернуть"))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, Some("Закрыть окно"))?,
        ],
    )?;
    Menu::with_items(app, &[&app_menu, &edit, &view, &window])
}

#[cfg(target_os = "macos")]
pub(super) fn on_mac_menu(app: &AppHandle, id: &str) {
    let focused = app.webview_windows().into_values().find(|w| w.is_focused().unwrap_or(false)).or_else(|| app.get_webview_window("main"));
    match id {
        "mac_quit" => quit(app),
        "mac_check_update" => {
            show_main(app);
            check_update(app);
        }
        "mac_reload" => {
            if let Some(w) = focused {
                let _ = w.eval("location.reload()");
            }
        }
        "mac_devtools" => {
            if let Some(w) = focused {
                if w.is_devtools_open() {
                    w.close_devtools();
                } else {
                    w.open_devtools();
                }
            }
        }
        _ => {}
    }
}
