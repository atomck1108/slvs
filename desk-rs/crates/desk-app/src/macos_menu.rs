//! Меню приложения macOS.

use super::*;

/// Меню приложения macOS: без пункта «Правка» в WKWebView не работают ⌘C/⌘V/⌘A; ⌘Q — настоящий
/// выход (а не прятанье в строку меню), ⌘R — перезагрузка, ⌥⌘I — инспектор.
#[cfg(target_os = "macos")]
pub(super) fn mac_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    use tauri::menu::Submenu;
    let lang = lang();
    let app_menu = Submenu::with_items(
        app,
        "S.L.V.S.",
        true,
        &[
            &PredefinedMenuItem::about(app, Some(lang.tr("О S.L.V.S.", "About S.L.V.S.")), None)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "mac_check_update", lang.tr("Проверить обновления", "Check for Updates…"), true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, Some(lang.tr("Скрыть S.L.V.S.", "Hide S.L.V.S.")))?,
            &PredefinedMenuItem::hide_others(app, Some(lang.tr("Скрыть остальные", "Hide Others")))?,
            &PredefinedMenuItem::show_all(app, Some(lang.tr("Показать все", "Show All")))?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "mac_quit", lang.tr("Завершить S.L.V.S.", "Quit S.L.V.S."), true, Some("CmdOrCtrl+Q"))?,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        lang.tr("Правка", "Edit"),
        true,
        &[
            &PredefinedMenuItem::undo(app, Some(lang.tr("Отменить", "Undo")))?,
            &PredefinedMenuItem::redo(app, Some(lang.tr("Повторить", "Redo")))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, Some(lang.tr("Вырезать", "Cut")))?,
            &PredefinedMenuItem::copy(app, Some(lang.tr("Копировать", "Copy")))?,
            &PredefinedMenuItem::paste(app, Some(lang.tr("Вставить", "Paste")))?,
            &PredefinedMenuItem::select_all(app, Some(lang.tr("Выбрать всё", "Select All")))?,
        ],
    )?;
    let view = Submenu::with_items(
        app,
        lang.tr("Вид", "View"),
        true,
        &[
            &MenuItem::with_id(app, "mac_reload", lang.tr("Перезагрузить", "Reload"), true, Some("CmdOrCtrl+R"))?,
            &MenuItem::with_id(app, "mac_devtools", lang.tr("Инспектор", "Inspector"), true, Some("Alt+CmdOrCtrl+I"))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::fullscreen(app, Some(lang.tr("Полный экран", "Enter Full Screen")))?,
        ],
    )?;
    let window = Submenu::with_items(
        app,
        lang.tr("Окно", "Window"),
        true,
        &[
            &PredefinedMenuItem::minimize(app, Some(lang.tr("Свернуть", "Minimize")))?,
            &PredefinedMenuItem::maximize(app, Some(lang.tr("Развернуть", "Zoom")))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, Some(lang.tr("Закрыть окно", "Close Window")))?,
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
