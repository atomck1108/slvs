//! Значок в трее: меню, щелчок, проверка обновлений.

use super::*;

fn tray_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let lang = lang();
    let open = MenuItem::with_id(app, "open", lang.tr("Открыть S.L.V.S.", "Open S.L.V.S."), true, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(
        app,
        "autostart",
        lang.tr("Запускать при входе в систему", "Start at login"),
        self_command().is_some(),
        autostart_enabled(),
        None::<&str>,
    )?;
    let check = MenuItem::with_id(app, "check_update", lang.tr("Проверить обновления", "Check for updates"), true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "quit", lang.tr("Выход", "Quit"), true, None::<&str>)?;
    let extra = crate::ext::tray_items(app)?;
    let (sep1, sep2, sep3) = (PredefinedMenuItem::separator(app)?, PredefinedMenuItem::separator(app)?, PredefinedMenuItem::separator(app)?);
    let mut items: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> = vec![&open, &sep1];
    if !extra.is_empty() {
        items.extend(extra.iter().map(|i| i as &dyn tauri::menu::IsMenuItem<tauri::Wry>));
        items.push(&sep2);
    }
    items.extend([&autostart as &dyn tauri::menu::IsMenuItem<tauri::Wry>, &check, &sep3, &exit]);
    Menu::with_items(app, &items)
}

/// Меню трея заново: галочки автозапуска и пунктов сборки.
pub(super) fn refresh_tray(app: &AppHandle) {
    if let (Some(tray), Ok(menu)) = (app.tray_by_id("main"), tray_menu(app)) {
        let _ = tray.set_menu(Some(menu));
    }
}

/// Язык сменили в Настройках своего сервера (`LangChanged`) — подписи трея и меню macOS заново.
/// С чужой панелью (порт был занят другим экземпляром) подписи остаются на языке запуска.
pub(super) fn watch_lang(app: &AppHandle, st: &AppState) {
    let Some(desk) = st.server.lock().unwrap().as_ref().map(|s| s.desk.clone()) else { return };
    let mut rx = desk.bus.subscribe();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                // Отстали от шины — событие могло потеряться: язык сверяем с конфигом всё равно.
                Ok(desk_server::types::DeskEvent::LangChanged { .. }) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
            let now = desk.config().lang;
            if now == lang() {
                continue;
            }
            set_lang(now);
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || relabel(&handle));
        }
    });
}

/// Подписи трея и меню macOS на текущем языке.
fn relabel(app: &AppHandle) {
    refresh_tray(app);
    #[cfg(target_os = "macos")]
    {
        if let Ok(menu) = crate::macos_menu::mac_menu(app) {
            let _ = app.set_menu(menu);
        }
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
            id => {
                if crate::ext::tray_event(app, id) {
                    refresh_tray(app);
                }
            }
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
