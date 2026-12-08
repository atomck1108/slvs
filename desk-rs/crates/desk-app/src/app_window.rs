//! Окна приложения: главное, своё (вложения), показ и выход.

use super::*;

const ICON_PNG: &[u8] = include_bytes!("../icons/icon.png");
/// Значку в трее хватает 64 px: панель всё равно сжимает до 22–24, а из 512 выходит мыльнее.
const TRAY_PNG: &[u8] = include_bytes!("../icons/64x64.png");

// ---------- окно ----------

pub(super) fn open_external(app: &AppHandle, url: &url::Url) {
    if EXTERNAL.iter().any(|s| url.scheme().eq_ignore_ascii_case(s)) {
        if let Err(e) = app.opener().open_url(url.as_str(), None::<&str>) {
            tracing::warn!("ссылка {url} не открылась: {e}");
        }
    }
}

pub(super) fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}
/// SIGTERM (скрипт обновления, выход из сеанса): закрыться как «Выход» — снимок для продолжения
/// работы после запуска и закрытие сессий (`RunEvent::Exit` → `server.close()`), а не обрыв.
#[cfg(unix)]
pub(super) fn watch_terminate(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) else { return };
        if term.recv().await.is_some() {
            tracing::info!("SIGTERM: закрываюсь со снимком для продолжения работы");
            quit(&app);
        }
    });
}

#[cfg(not(unix))]
pub(super) fn watch_terminate(_app: &AppHandle) {}

pub(super) fn quit(app: &AppHandle) {
    app.state::<Arc<AppState>>().quitting.store(true, Ordering::SeqCst);
    app.exit(0);
}
pub(super) fn icon() -> tauri::image::Image<'static> {
    tauri::image::Image::from_bytes(ICON_PNG).expect("icons/icon.png")
}

pub(super) fn tray_icon() -> tauri::image::Image<'static> {
    tauri::image::Image::from_bytes(TRAY_PNG).expect("icons/64x64.png")
}

/// Переход внутри своего происхождения — в окне, всё остальное — в системе.
fn guard_navigation(app: &AppHandle, origin: url::Origin) -> impl Fn(&url::Url) -> bool + Send + 'static {
    let app = app.clone();
    move |u| {
        if u.origin() == origin {
            true
        } else {
            open_external(&app, u);
            false
        }
    }
}

/// Ссылка «скачать» (файл из `share_file`, вложение): без обработчика WebKitGTK молча отменяет
/// загрузку. Путь предлагает wry — папка «Загрузки» и имя без перезаписи («имя (1).md»); по
/// окончании файл показывается в файловом менеджере (на macOS путь не приходит — папка загрузок).
fn on_download(app: &AppHandle) -> impl Fn(tauri::Webview, DownloadEvent<'_>) -> bool + Send + Sync + 'static {
    let app = app.clone();
    move |_webview, event| {
        match event {
            DownloadEvent::Requested { url, destination } => tracing::info!("скачивание {url} → {}", destination.display()),
            DownloadEvent::Finished { url, path, success } => {
                if !success {
                    tracing::warn!("скачивание {url} не удалось");
                } else if let Some(p) = path.filter(|p| p.is_file()) {
                    let _ = app.opener().reveal_item_in_dir(p);
                } else if let Some(dir) = dirs::download_dir() {
                    let _ = app.opener().open_path(dir.to_string_lossy(), None::<&str>);
                }
            }
            _ => {}
        }
        true
    }
}

fn open_own_window(app: &AppHandle, url: url::Url) {
    let n = app.state::<Arc<AppState>>().windows.fetch_add(1, Ordering::SeqCst);
    let origin = url.origin();
    let built = WebviewWindowBuilder::new(app, format!("child-{n}"), WebviewUrl::External(url))
        .title("S.L.V.S.")
        .inner_size(1100.0, 800.0)
        .disable_drag_drop_handler()
        .icon(icon())
        .map(|b| b.on_navigation(guard_navigation(app, origin)).on_download(on_download(app)))
        .and_then(|b| b.build());
    if let Ok(w) = built {
        install_keys(&w, app.clone());
    }
}

pub(super) fn create_main_window(app: &AppHandle, url: url::Url, hidden: bool) -> tauri::Result<WebviewWindow> {
    let data_dir = app.state::<Arc<AppState>>().data_dir.clone();
    let saved = load_window_state(&data_dir);
    let bounds = saved.bounds.filter(|b| on_screen(app, b));
    let origin = url.origin();
    let new_origin = origin.clone();
    let new_app = app.clone();
    let nav = guard_navigation(app, origin);
    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
        .title("S.L.V.S.")
        .min_inner_size(960.0, 600.0)
        // Иначе Tauri сам перехватывает перетаскивание файлов, и до страницы (вложения в чате
        // Claude) событие drop не доходит.
        .disable_drag_drop_handler()
        .visible(false)
        .icon(icon())?
        // obsidian://, vscode:// и чужие ссылки уводили бы само окно — открываем в системе.
        .on_navigation(nav)
        .on_download(on_download(app))
        // Вложения Redmine и прочие свои страницы — в отдельном окне, всё внешнее — в системе.
        .on_new_window(move |u, _features| {
            if u.origin() == new_origin {
                let app = new_app.clone();
                let _ = new_app.run_on_main_thread(move || open_own_window(&app, u));
            } else {
                open_external(&new_app, &u);
            }
            NewWindowResponse::Deny
        });
    // Замер ввода (`bench/wk_typing.py`, BENCH_APP): пробник страницы. Без переменной ничего не ставится.
    if let Some(js) = std::env::var_os("SLVS_BENCH_JS").and_then(|p| std::fs::read_to_string(p).ok()) {
        builder = builder.initialization_script(&js);
    }
    builder = match bounds {
        Some(b) => builder.inner_size(b.width, b.height).position(b.x, b.y),
        None => builder.inner_size(1480.0, 940.0),
    };
    let window = builder.build()?;
    if saved.maximized == Some(true) {
        let _ = window.maximize();
    }
    if !hidden {
        window.show()?;
    }
    install_keys(&window, app.clone());
    // Поле ввода чата — виджет окна поверх страницы: печать не ждёт главного потока страницы.
    native_composer::install(&window, app.clone());
    Ok(window)
}
