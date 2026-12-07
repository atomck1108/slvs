//! Значок в трее: меню, щелчок, проверка обновлений.

use super::*;

fn tray_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let open = MenuItem::with_id(app, "open", "Открыть S.L.V.S.", true, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(
        app,
        "autostart",
        "Запускать при входе в систему",
        self_command().is_some(),
        autostart_enabled(),
        None::<&str>,
    )?;
    let check = MenuItem::with_id(app, "check_update", "Проверить обновления", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "quit", "Выход", true, None::<&str>)?;
    let cs = companion_window::state(app);
    let companion = CheckMenuItem::with_id(app, "companion", "Компаньон на рабочем столе", true, cs.open, None::<&str>)?;
    let on_top = CheckMenuItem::with_id(app, "companion_top", "Компаньон поверх окон", true, cs.on_top, None::<&str>)?;
    Menu::with_items(
        app,
        &[
            &open,
            &PredefinedMenuItem::separator(app)?,
            &companion,
            &on_top,
            &PredefinedMenuItem::separator(app)?,
            &autostart,
            &check,
            &PredefinedMenuItem::separator(app)?,
            &exit,
        ],
    )
}

/// Меню трея заново: галочки автозапуска и окна компаньона.
pub(super) fn refresh_tray(app: &AppHandle) {
    if let (Some(tray), Ok(menu)) = (app.tray_by_id("main"), tray_menu(app)) {
        let _ = tray.set_menu(Some(menu));
    }
}

pub(super) fn create_tray(app: &AppHandle, data: PathBuf) -> tauri::Result<()> {
    TrayIconBuilder::with_id("main")
        .icon(tray_icon())
        .tooltip("S.L.V.S.")
        .menu(&tray_menu(app)?)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "open" => show_main(app),
            "quit" => quit(app),
            "check_update" => {
                show_main(app);
                check_update(app);
            }
            "autostart" => {
                set_autostart(&data, !autostart_enabled());
                refresh_tray(app);
            }
            "companion" => {
                companion_window::toggle(app);
                refresh_tray(app);
            }
            "companion_top" => {
                companion_window::set_on_top(app, !companion_window::state(app).on_top);
                refresh_tray(app);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let tauri::tray::TrayIconEvent::Click { button: tauri::tray::MouseButton::Left, .. } = event {
                let app = tray.app_handle();
                if let Some(w) = app.get_webview_window("main") {
                    if w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false) {
                        let _ = w.hide();
                    } else {
                        show_main(app);
                    }
                }
            }
        })
        .build(app)?;
    Ok(())
}

/// Проверка обновлений через API панели: итог (плашка или «последняя версия») показывает окно.
pub(super) fn check_update(app: &AppHandle) {
    let Some(base) = app.state::<Arc<AppState>>().url.lock().unwrap().clone() else { return };
    tauri::async_runtime::spawn(async move {
        let Ok(url) = base.join("/api/update/check") else { return };
        // Проверка — git fetch: до полутора минут на медленной сети.
        if let Err(e) = desk_server::util::http_post_local(url.as_str(), std::time::Duration::from_secs(120)).await {
            tracing::error!("Проверка обновлений: {e:#}");
        }
    });
}
