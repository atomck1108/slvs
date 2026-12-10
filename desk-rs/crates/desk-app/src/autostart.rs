//! Настройки приложения (`app.json`) и автозапуск при входе в систему.

use super::*;

// ---------- настройки приложения ----------

#[derive(Default, Serialize, Deserialize)]
struct AppPrefs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    autostart: Option<bool>,
}

fn load_prefs(data: &Path) -> AppPrefs {
    std::fs::read_to_string(data.join("app.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_prefs(data: &Path, prefs: &AppPrefs) {
    let _ = std::fs::create_dir_all(data);
    let _ = std::fs::write(data.join("app.json"), serde_json::to_string_pretty(prefs).unwrap_or_default());
}

// ---------- автозапуск ----------

/// macOS: агент launchd `~/Library/LaunchAgents/local.slvs.plist` (запуск при входе, `--hidden`).
#[cfg(target_os = "macos")]
mod mac_autostart {
    use std::path::PathBuf;

    pub fn file() -> PathBuf {
        dirs::home_dir().unwrap_or_default().join("Library/LaunchAgents/local.slvs.plist")
    }

    /// Бинарник внутри установленного `.app`; без упаковки (cargo run) автозапуск не настраиваем.
    pub fn self_command() -> Option<String> {
        std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()).filter(|p| p.contains(".app/Contents/MacOS/"))
    }

    fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    }

    pub fn plist(command: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n<dict>\n\
  <key>Label</key><string>local.slvs</string>\n\
  <key>ProgramArguments</key><array><string>{}</string><string>--hidden</string></array>\n\
  <key>RunAtLoad</key><true/>\n\
  <key>ProcessType</key><string>Interactive</string>\n\
</dict>\n</plist>\n",
            xml_escape(command)
        )
    }
}

#[cfg(target_os = "macos")]
fn autostart_file() -> PathBuf {
    mac_autostart::file()
}

#[cfg(target_os = "macos")]
pub(super) fn self_command() -> Option<String> {
    mac_autostart::self_command()
}

#[cfg(target_os = "macos")]
pub(super) fn set_autostart(data: &Path, enabled: bool) {
    let mut prefs = load_prefs(data);
    prefs.autostart = Some(enabled);
    save_prefs(data, &prefs);
    let file = autostart_file();
    let Some(command) = self_command().filter(|_| enabled) else {
        let _ = std::fs::remove_file(&file);
        return;
    };
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, mac_autostart::plist(&command));
}

#[cfg(not(target_os = "macos"))]
fn autostart_dir() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config"));
    base.join("autostart")
}

#[cfg(not(target_os = "macos"))]
fn autostart_file() -> PathBuf {
    autostart_dir().join("slvs.desktop")
}

#[cfg(not(target_os = "macos"))]
/// Чем запускать себя: AppImage знает свой путь в `$APPIMAGE`; без упаковки автозапуск не настраиваем.
pub(super) fn self_command() -> Option<String> {
    std::env::var("APPIMAGE").ok().filter(|s| !s.is_empty())
}

pub(super) fn autostart_enabled() -> bool {
    autostart_file().exists()
}

#[cfg(not(target_os = "macos"))]
pub(super) fn set_autostart(data: &Path, enabled: bool) {
    let mut prefs = load_prefs(data);
    prefs.autostart = Some(enabled);
    save_prefs(data, &prefs);
    crate::ext::autostart_cleanup(&autostart_dir());
    let file = autostart_file();
    let Some(command) = self_command().filter(|_| enabled) else {
        let _ = std::fs::remove_file(&file);
        return;
    };
    let icon = dirs::home_dir().unwrap_or_default().join(".local/share/icons/hicolor/512x512/apps/slvs.png");
    let text = [
        "[Desktop Entry]".to_string(),
        "Type=Application".into(),
        "Name=S.L.V.S.".into(),
        // Подпись на языке рабочего стола: `Comment[ru]` для русской локали, иначе английская.
        "Comment=S.L.V.S. projects panel".into(),
        "Comment[ru]=Панель проектов S.L.V.S.".into(),
        format!("Exec=\"{command}\" --hidden"),
        format!("Icon={}", icon.display()),
        "Terminal=false".into(),
        "X-GNOME-Autostart-enabled=true".into(),
        "X-KDE-autostart-after=panel".into(),
        String::new(),
    ]
    .join("\n");
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, text);
}

/// Автозапуск включён по умолчанию; путь к AppImage обновляем на каждом старте.
pub(super) fn sync_autostart(data: &Path) {
    if self_command().is_none() {
        return;
    }
    set_autostart(data, load_prefs(data).autostart.unwrap_or(true));
}
