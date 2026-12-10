//! S.L.V.S.: окно Tauri 2 вокруг `desk-server` — замена `workspaCE/electron/main.ts`.
//!
//! * Сервер панели поднимается внутри на `127.0.0.1:4317`; если там уже панель (`desk-server`
//!   или другой экземпляр) — окно подключается к ней, если порт занят чем-то другим — берёт свободный.
//! * Одно окно на запуск (второй запуск разворачивает первое), крестик прячет в трей.
//! * Внешние ссылки (`http(s)`, `obsidian:`, `vscode:`, `mailto:`) — в системе; свои страницы
//!   (вложения Redmine) — в отдельном окне. Щелчок по ссылке страница отдаёт команде
//!   `open_external` (`links.rs`); перехват навигации и новых окон — запасной путь.
//! * F5 / Ctrl+R — перезагрузка, F12 / Ctrl+Shift+I — инспектор, Ctrl+Q — выход.
//! * Автозапуск (`~/.config/autostart/slvs.desktop`, `--hidden`), положение окна (`DATA_DIR/window.json`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Сборка владельца (`src/private`, в публичный архив не входит) или публичный набор (`ext.rs`).
#[cfg(slvs_private)]
#[path = "private/mod.rs"]
mod ext;
#[cfg(not(slvs_private))]
mod ext;
mod app_window;
// Уведомления с кнопками и родное поле ввода — только Linux (D-Bus, GTK); на других ОС модули не вызываются.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod approvals_notify;
mod autostart;
mod keys;
mod links;
#[cfg(target_os = "macos")]
mod macos_menu;
mod media;
mod native_clipboard;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod native_composer;
mod startup;
mod tray;
mod window_state;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use desk_server::i18n::Lang;
use serde::{Deserialize, Serialize};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::webview::{DownloadEvent, NewWindowResponse};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_opener::OpenerExt;

use app_window::{create_main_window, quit, show_main, tray_icon, watch_terminate};
use autostart::{autostart_enabled, self_command, set_autostart, sync_autostart};
#[cfg(target_os = "linux")]
use keys::global_key;
use keys::install_keys;
use links::EXTERNAL;
#[cfg(target_os = "macos")]
use macos_menu::{mac_menu, on_mac_menu};
use startup::{apply_startup_settings, ensure_server, fatal};
#[cfg(target_os = "macos")]
use tray::check_update;
use tray::{create_tray, refresh_tray, watch_lang};
use window_state::{load_window_state, on_screen, save_window_state};

/// Язык подписей окна (трей, меню macOS, уведомления, ошибки): 0 — ещё не задан, 1 — ru, 2 — en.
static LANG: AtomicU8 = AtomicU8::new(0);

/// Язык подписей окна: `ui.lang` при запуске ([`apply_startup_settings`]), потом — по
/// `LangChanged` своего сервера ([`watch_lang`]); до чтения настроек — язык системы.
fn lang() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::Ru,
        2 => Lang::En,
        // Тексты в тестах русские, а локаль машины, где они идут, бывает любой.
        _ if cfg!(test) => Lang::Ru,
        _ => desk_server::i18n::system_lang(&desk_server::config::ProcessEnv),
    }
}

fn set_lang(lang: Lang) {
    LANG.store(if lang.is_en() { 2 } else { 1 }, Ordering::Relaxed);
}

struct AppState {
    data_dir: PathBuf,
    server: Mutex<Option<desk_server::RunningServer>>,
    /// true — выходим по-настоящему (меню трея, Ctrl+Q); иначе крестик прячет окно в трей.
    quitting: AtomicBool,
    has_tray: AtomicBool,
    windows: AtomicU32,
    /// Адрес панели (свой сервер или уже запущенный) — для «Проверить обновления» из трея.
    url: Mutex<Option<url::Url>>,
}

/// Команды страницы (сверх них — команды сборки, `ext::handler`).
fn handler() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![native_clipboard::read_clipboard, links::open_external, native_composer::composer]
}

fn main() {
    // `slvs --setup` (установщик Windows) и `slvs --cliproxy-autostart` (ключ Run): без окна, до Tauri
    // и single-instance — иначе второй запуск просто показал бы уже открытое окно.
    if let Some(code) = desk_server::tools_setup::cli(&std::env::args().collect::<Vec<_>>()) {
        std::process::exit(code);
    }
    let render = apply_startup_settings();
    desk_server::mem::tune_allocator();
    // Свой рантайм для Tauri и сервера: 2–4 нити вместо нити на каждое ядро.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4)))
        .enable_all()
        .build()
        .unwrap_or_else(|e| fatal(&format!("tokio: {e}")));
    tauri::async_runtime::set(runtime.handle().clone());
    // Та же папка данных, что у desk-server.
    let data_dir = desk_server::config::data_dir(&desk_server::config::ProcessEnv);
    // Консоль и DATA_DIR/logs/desk-<дата>.log.
    desk_server::daylog::init_tracing(&data_dir);
    tracing::info!(
        "Режим отрисовки: {} ({}){}",
        render.effective,
        render.reason,
        render.set.iter().map(|(k, v)| format!(", {k}={v}")).collect::<String>()
    );
    let hidden = std::env::args().any(|a| a == "--hidden");
    let state = Arc::new(AppState {
        data_dir,
        server: Mutex::new(None),
        quitting: AtomicBool::new(false),
        has_tray: AtomicBool::new(false),
        windows: AtomicU32::new(0),
        url: Mutex::new(None),
    });

    let app = tauri::Builder::default()
        // Повторный запуск показывает уже работающее окно, в том числе спрятанное в трей.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_opener::init())
        // Разговор голосом: микрофон своей панели (`media.rs`).
        .on_permission_request(|webview, kind| media::decide(kind, webview.url().ok().as_ref()))
        .invoke_handler({
            let (common, extra) = (handler(), ext::handler());
            move |invoke| if ext::has_command(invoke.message.command()) { extra(invoke) } else { common(invoke) }
        })
        .manage(state);
    let app = ext::manage(app)
        .setup(move |app| {
            let handle = app.handle().clone();
            let st = handle.state::<Arc<AppState>>().inner().clone();
            #[cfg(target_os = "macos")]
            match mac_menu(&handle) {
                Ok(menu) => {
                    let _ = handle.set_menu(menu);
                    handle.on_menu_event(|app, event| on_mac_menu(app, event.id().as_ref()));
                }
                Err(e) => tracing::error!("Меню macOS: {e}"),
            }
            match create_tray(&handle, st.data_dir.clone()) {
                Ok(()) => st.has_tray.store(true, Ordering::SeqCst),
                // Без трея крестик закрывает приложение.
                Err(e) => tracing::error!("Трей недоступен: {e}"),
            }
            sync_autostart(&st.data_dir);
            // Вставка картинок без wl-paste/xclip: сервер внутри окна читает буфер сам.
            native_clipboard::register();
            let url = tauri::async_runtime::block_on(ensure_server(&st)).unwrap_or_else(|e| fatal(&format!("{e:#}")));
            tracing::info!("S.L.V.S.: {url}");
            *st.url.lock().unwrap() = Some(url.clone());
            create_main_window(&handle, url.clone(), hidden)?;
            ext::restore(&handle);
            refresh_tray(&handle);
            watch_lang(&handle, &st);
            approvals_notify::start(&handle, &url);
            watch_terminate(&handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            if ext::on_window_event(window, event) {
                return;
            }
            if window.label() != "main" {
                return;
            }
            let app = window.app_handle();
            let st = app.state::<Arc<AppState>>();
            if let WindowEvent::CloseRequested { api, .. } = event {
                if let Some(w) = app.get_webview_window("main") {
                    save_window_state(&st.data_dir, &w);
                }
                // Крестик прячет окно в трей: панель, доска и сессии Claude продолжают работать.
                if !st.quitting.load(Ordering::SeqCst) && st.has_tray.load(Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| fatal(&e.to_string()));

    app.run(|app, event| match event {
        RunEvent::ExitRequested { api, code, .. } => {
            let st = app.state::<Arc<AppState>>();
            // Окно спрятано, а не закрыто: без явного выхода живём в трее.
            if code.is_none() && st.has_tray.load(Ordering::SeqCst) && !st.quitting.load(Ordering::SeqCst) {
                api.prevent_exit();
            }
        }
        // macOS: щелчок по значку в Dock, когда окно спрятано, — показать его.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_main(app),
        RunEvent::Exit => {
            let st = app.state::<Arc<AppState>>();
            if let Some(w) = app.get_webview_window("main") {
                save_window_state(&st.data_dir, &w);
            }
            ext::on_exit(app);
            // Закрываем процессы claude и сервер вместе с окном.
            let server = st.server.lock().unwrap().take();
            if let Some(server) = server {
                tauri::async_runtime::block_on(server.close());
            }
        }
        _ => {}
    });
}
