//! Запуск: свой сервер панели, режим отрисовки, аварийный выход.

use super::*;

/// Свой сервер на привычном порту; если там уже панель — подключаемся к ней; иначе любой свободный.
pub(super) async fn ensure_server(state: &AppState) -> anyhow::Result<url::Url> {
    let desk = desk_server::desk_from_env()?;
    let port = desk.config().port;
    let running = match desk_server::start_server(desk.clone(), port).await {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            if desk_server::is_desk_running(port).await {
                return Ok(url::Url::parse(&format!("http://localhost:{port}"))?);
            }
            // Порт занят чем-то другим (тема и свёрнутые группы тогда не сохранятся между запусками).
            desk_server::start_server(desk, 0).await?
        }
        Err(e) => return Err(e.into()),
    };
    desk_server::attach_claude(&running.desk);
    let url = url::Url::parse(&format!("http://localhost:{}", running.port))?;
    *state.server.lock().unwrap() = Some(running);
    Ok(url)
}

pub(super) fn fatal(message: &str) -> ! {
    eprintln!("S.L.V.S. не запустился: {message}");
    // Ошибка бывает и до чтения настроек: тогда `lang()` — язык системы.
    let title = lang().tr("S.L.V.S. не запустился", "S.L.V.S. failed to start");
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("notify-send").args([title, message]).status();
    }
    #[cfg(target_os = "macos")]
    {
        let text = message.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display alert \"{title}\" message \"{text}\" as critical");
        let _ = std::process::Command::new("osascript").args(["-e", &script]).status();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (title, text) = (wide(title), wide(message));
        // SAFETY: обе строки с нулём на конце живут до конца вызова; окна-владельца нет.
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
    }
    std::process::exit(1);
}

/// Настройки до первой нити процесса: режим отрисовки WebKitGTK (`ui.renderMode`,
/// `desk_server::render_mode`; переменные окружения — до создания WebKit) и язык подписей окна (`ui.lang`).
pub(super) fn apply_startup_settings() -> &'static desk_server::render_mode::Decision {
    use desk_server::config::{load_merged, Paths, ProcessEnv};
    let merged = load_merged(&Paths::detect(&ProcessEnv)).unwrap_or_default();
    set_lang(desk_server::i18n::resolve(merged["ui"]["lang"].as_str(), &ProcessEnv));
    desk_server::render_mode::apply(desk_server::render_mode::RenderMode::from_config(&merged["ui"]))
}
