//! Ссылки со страницы панели: команда окна `open_external` (разрешение `allow-open-external`,
//! `capabilities/links.json`). Щелчок по ссылке в чате обрабатывает страница (`web/src/links.ts`)
//! и зовёт эту команду — не полагаясь на перехват навигации и новых окон WebKitGTK.
//!
//! * `http(s)`, `mailto:`, `obsidian:`, `vscode:` — в системе (браузер, почта, Obsidian);
//! * `file://` — только существующий файл или папка на этом ПК, и не запуском, а показом в
//!   файловом менеджере: ссылку пишет модель, а открытие `.desktop` или скрипта его бы запустило;
//! * остальное (`javascript:`, `data:`, чужой хост в `file://`) — отказ.

use std::path::PathBuf;

use desk_server::i18n::Lang;
use tauri_plugin_opener::OpenerExt;

/// Схемы, которые открывает система.
pub const EXTERNAL: [&str; 5] = ["http", "https", "obsidian", "vscode", "mailto"];

#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Url(String),
    Reveal(PathBuf),
}

/// Куда вести ссылку; `Err` — объяснение для страницы.
pub fn target(raw: &str) -> Result<Target, String> {
    let lang = crate::lang();
    let u = url::Url::parse(raw.trim()).map_err(|e| format!("{}: {e}", lang.tr("Не адрес", "Not an address")))?;
    let scheme = u.scheme().to_ascii_lowercase();
    if EXTERNAL.contains(&scheme.as_str()) {
        return Ok(Target::Url(u.to_string()));
    }
    if scheme == "file" {
        if u.host_str().is_some_and(|h| !h.is_empty() && h != "localhost") {
            return Err(lang.tr("Файл на другом компьютере не открываю", "Files on another computer are not opened").into());
        }
        let path = u.to_file_path().map_err(|_| lang.tr("Не путь к файлу", "Not a file path").to_string())?;
        if !path.is_absolute() || !path.exists() {
            return Err(format!("{}: {}", lang.tr("Нет такого файла", "No such file"), path.display()));
        }
        return Ok(Target::Reveal(path));
    }
    Err(match lang {
        Lang::Ru => format!("Ссылки «{scheme}:» не открываю"),
        Lang::En => format!("\"{scheme}:\" links are not opened"),
    })
}

/// Открыть ссылку со страницы панели в системе.
#[tauri::command]
pub fn open_external(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let r = match target(&url)? {
        Target::Url(u) => app.opener().open_url(u, None::<&str>),
        Target::Reveal(p) => app.opener().reveal_item_in_dir(p),
    };
    r.map_err(|e| {
        tracing::warn!("ссылка {url} не открылась: {e}");
        e.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_schemes_open_in_system() {
        assert_eq!(target("https://github.com/a/b/pull/1").unwrap(), Target::Url("https://github.com/a/b/pull/1".into()));
        assert_eq!(target("HTTP://Example.com").unwrap(), Target::Url("http://example.com/".into()));
        assert!(matches!(target("mailto:a@b.c"), Ok(Target::Url(_))));
        assert!(matches!(target("obsidian://open?vault=v&file=f"), Ok(Target::Url(_))));
    }

    #[test]
    fn files_only_existing_and_local_and_only_revealed() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("отчёт 1.md");
        std::fs::write(&f, "x").unwrap();
        let url = url::Url::from_file_path(&f).unwrap();
        assert_eq!(target(url.as_str()).unwrap(), Target::Reveal(f.clone()));
        assert!(target("file:///nope/never/here.txt").unwrap_err().contains("Нет такого файла"));
        assert!(target("file://evil.example/share/x").is_err());
    }

    #[test]
    fn other_schemes_refused() {
        for bad in ["javascript:alert(1)", "data:text/html,x", "ftp://x/y", "smb://host/share", "не адрес"] {
            assert!(target(bad).is_err(), "{bad}");
        }
    }
}
