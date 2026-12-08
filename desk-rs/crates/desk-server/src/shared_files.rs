//! Картинки и файлы от модели владельцу: инструменты `show_image` и `share_file` сервера MCP `slvs`
//! (у куратора и агентов задач — MCP доски, у остальных чатов — тот же маршрут `/mcp/board` с токеном
//! чата проекта, `Role::Chat`).
//!
//! Файл берётся только из папок сессии (проект, worktree, вложения, файлы проекта, `/tmp`), копия
//! ложится в `uploads/<проект>/shared/`; уже лежащий во вложениях (скриншот из отчёта агента,
//! картинка владельца) не копируется второй раз. Большой PNG получает уменьшенное превью
//! (`*.preview.png`, длинная сторона до [`PREVIEW_SIDE`]). Результат вызова — JSON с адресами:
//! лента панели рисует его картинкой или файлом с подписью (вызов — в транскрипте, поэтому
//! показанное переживает перезапуск и `--resume`).
//!
//! Ещё здесь `GET /api/claude/local-image?path=`: миниатюра картинки, которую модель прочитала
//! (`Read`), — те же корни, только картинки.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail};
use rand::RngCore;
use serde_json::{json, Value};

use crate::util::encode_uri_component;
use crate::Desk;

/// Предел файла, который модель показывает или отдаёт владельцу (как у вложений).
pub const MAX_SHARE: u64 = crate::uploads::MAX_FILE as u64;
/// Длинная сторона превью.
pub const PREVIEW_SIDE: u32 = 1600;
/// Превью делается, если картинка больше этого или длиннее [`PREVIEW_SIDE`].
const PREVIEW_FROM: u64 = 1024 * 1024;
/// Картинки, которые лента показывает картинкой (SVG — только файлом: в нём бывает код).
pub const RASTER: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];
pub const TOOLS: [&str; 2] = ["mcp__slvs__show_image", "mcp__slvs__share_file"];
/// Строка в промпт каждой сессии.
pub const PROMPT_LINE: &str = "To show the owner a screenshot or image use mcp__slvs__show_image(path, caption); to hand over a file (log, archive, SVG) use mcp__slvs__share_file(path, caption): the panel shows it in the chat. The path is from project folders, a worktree, attachments or /tmp.";

pub fn tools() -> Vec<Value> {
    let props = json!({
        "path": { "type": "string", "description": "absolute file path (project folder, worktree, attachments, /tmp)" },
        "caption": { "type": "string", "description": "caption for the owner (optional)" }
    });
    let mb = crate::uploads::MAX_FILE / 1024 / 1024;
    vec![
        json!({
            "name": "show_image",
            "description": format!("Show the owner an image in the panel chat (screenshot, chart): png, jpg, webp, gif up to {mb} MB. The owner sees it at once with the caption; the model does not receive it again."),
            "inputSchema": { "type": "object", "properties": props, "required": ["path"] }
        }),
        json!({
            "name": "share_file",
            "description": format!("Hand the owner a file in the panel chat (a download link): log, archive, SVG, report — up to {mb} MB."),
            "inputSchema": { "type": "object", "properties": props, "required": ["path"] }
        }),
    ]
}

pub fn is_tool(name: &str) -> bool {
    matches!(name, "show_image" | "share_file")
}

/// Временные папки: `/tmp` и `$TMPDIR`.
pub fn temp_roots() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("/tmp"), std::env::temp_dir()];
    v.dedup();
    v
}

fn canon(roots: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = roots.into_iter().filter_map(|r| std::fs::canonicalize(&r).ok()).collect();
    out.sort();
    out.dedup();
    out
}

/// Папки обычного чата проекта: рабочая папка, `--add-dir`, вложения, `/tmp`.
pub fn chat_roots(desk: &Desk, pid: &str) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = vec![crate::uploads::uploads_dir(&desk.paths.data_dir, pid)];
    if let Ok(s) = crate::projects::claude_setup(&desk.config(), pid) {
        roots.push(PathBuf::from(&s.cwd));
        roots.extend(s.additional_directories.iter().map(PathBuf::from));
    }
    roots.extend(temp_roots());
    canon(roots)
}

/// Папки, из которых панель вообще отдаёт картинки (миниатюры `Read`): все проекты, вложения, файлы проектов, `/tmp`.
pub fn all_roots(desk: &Desk) -> Vec<PathBuf> {
    let mut roots = vec![crate::uploads::uploads_root(&desk.paths.data_dir), desk.paths.data_dir.join("projects")];
    for pid in desk.config().project_ids() {
        if let Ok(s) = crate::projects::claude_setup(&desk.config(), &pid) {
            roots.push(PathBuf::from(&s.cwd));
            roots.extend(s.additional_directories.iter().map(PathBuf::from));
        }
        if let Some(ctx) = crate::board::project_ctx(&desk.config(), &pid) {
            roots.extend(ctx.dirs.iter().map(PathBuf::from));
            roots.extend(ctx.repos.iter().map(|(_, p)| PathBuf::from(p)));
        }
    }
    roots.extend(temp_roots());
    canon(roots)
}

/// Проверенный файл из корней: канонический путь и размер.
pub fn checked(path: &str, roots: &[PathBuf], max: u64) -> anyhow::Result<(PathBuf, u64)> {
    let p = path.trim().strip_prefix("file://").unwrap_or(path.trim());
    if !p.starts_with('/') {
        bail!("Нужен абсолютный путь: {p}");
    }
    let src = std::fs::canonicalize(p).map_err(|e| anyhow!("Файл {p}: {e}"))?;
    if !roots.iter().any(|r| src.starts_with(r)) {
        bail!("Файл {p} вне папок сессии (проект, worktree, вложения, /tmp) — показать его нельзя");
    }
    let meta = std::fs::metadata(&src)?;
    if !meta.is_file() {
        bail!("{p} — не файл");
    }
    if meta.len() > max {
        bail!("Файл {p} больше {} МБ ({})", max / 1024 / 1024, crate::uploads::human_size(meta.len() as usize));
    }
    Ok((src, meta.len()))
}

pub fn mime_of(path: &Path) -> String {
    mime_guess::from_path(path).first_raw().unwrap_or("application/octet-stream").to_string()
}

/// Адрес файла из `uploads/`: `/api/claude/uploads/<проект>/<путь>`; вне `uploads/` — `None`.
pub fn upload_url(data_dir: &Path, full: &Path) -> Option<String> {
    let root = std::fs::canonicalize(crate::uploads::uploads_root(data_dir)).ok()?;
    let rel = full.strip_prefix(&root).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if parts.len() < 2 || parts.iter().any(|p| p == ".." || p.is_empty()) {
        return None;
    }
    Some(format!("/api/claude/uploads/{}", parts.iter().map(|p| encode_uri_component(p)).collect::<Vec<_>>().join("/")))
}

/// Уменьшенное превью большого PNG рядом с файлом; `None` — не нужно или формат не разобрать.
pub fn make_preview(full: &Path, size: u64) -> Option<PathBuf> {
    if mime_of(full) != "image/png" {
        return None;
    }
    let (w, h) = image::image_dimensions(full).ok()?;
    if size <= PREVIEW_FROM && w.max(h) <= PREVIEW_SIDE {
        return None;
    }
    let stem = full.file_stem()?.to_string_lossy().into_owned();
    let out = full.with_file_name(format!("{stem}.preview.png"));
    if out.is_file() {
        return Some(out);
    }
    let img = image::ImageReader::open(full).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let small = img.thumbnail(PREVIEW_SIDE, PREVIEW_SIDE);
    small.save_with_format(&out, image::ImageFormat::Png).ok()?;
    Some(out)
}

fn stamp() -> String {
    let mut rnd = [0u8; 3];
    rand::thread_rng().fill_bytes(&mut rnd);
    format!("{:x}-{}", crate::util::now_millis(), hex::encode(rnd))
}

/// Показать (`image`) или отдать файл владельцу: копия в `uploads/<проект>/shared/` (если файл
/// уже во вложениях — без копии), превью, описание для ленты.
pub fn share(data_dir: &Path, pid: &str, roots: &[PathBuf], path: &str, caption: Option<&str>, image: bool) -> anyhow::Result<Value> {
    let (src, size) = checked(path, roots, MAX_SHARE)?;
    let mime = mime_of(&src);
    let raster = RASTER.contains(&mime.as_str());
    let mut note = None;
    if image && !raster {
        if mime == "image/svg+xml" {
            note = Some("SVG показан файлом");
        } else {
            bail!("show_image показывает png, jpg, webp и gif ({mime} — через share_file)");
        }
    }
    let uploads = std::fs::canonicalize(crate::uploads::ensure_uploads_dir(data_dir, pid)?)?;
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let saved = if upload_url(data_dir, &src).is_some() {
        src.clone()
    } else {
        let dir = uploads.join("shared");
        std::fs::create_dir_all(&dir)?;
        let target = dir.join(format!("{}-{}", stamp(), crate::uploads::safe_segment(&name)));
        std::fs::copy(&src, &target)?;
        target
    };
    let url = upload_url(data_dir, &saved).ok_or_else(|| anyhow!("Не удалось положить файл во вложения"))?;
    let shown_image = image && raster;
    let preview = if shown_image { make_preview(&saved, size).and_then(|p| upload_url(data_dir, &p)) } else { None };
    let caption = caption.map(str::trim).filter(|c| !c.is_empty());
    Ok(json!({
        "ok": true,
        "shown": if shown_image { "image" } else { "file" },
        "name": name,
        "mime": mime,
        "size": size,
        "url": url,
        "preview": preview,
        "caption": caption,
        "path": saved.to_string_lossy(),
        "note": note,
    }))
}

/// Вызов `show_image`/`share_file` от сессии MCP `slvs`.
pub async fn call(desk: &Arc<Desk>, pid: &str, roots: Vec<PathBuf>, name: &str, a: &Value, curator: bool) -> anyhow::Result<Value> {
    let path = a.get("path").or_else(|| a.get("file")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("Нужен параметр path"))?.to_string();
    let caption = a.get("caption").and_then(Value::as_str).map(String::from);
    let image = name == "show_image";
    let data_dir = desk.paths.data_dir.clone();
    let p = pid.to_string();
    let c = caption.clone();
    let v = tokio::task::spawn_blocking(move || share(&data_dir, &p, &roots, &path, c.as_deref(), image)).await.map_err(|e| anyhow!("{e}"))??;
    // Куратор показал картинку — уведомление на телефон с превью (если браузер умеет `image`).
    if curator && v["shown"] == "image" {
        let what = caption.as_deref().map(str::trim).filter(|c| !c.is_empty()).unwrap_or_else(|| v["name"].as_str().unwrap_or("картинка"));
        let project = crate::board::project_ctx(&desk.config(), pid).map(|c| c.name).unwrap_or_else(|| pid.to_string());
        let payload = json!({
            "title": format!("Куратор {project} показывает"),
            "body": crate::board::store::clip(what, 120),
            "url": format!("#/p/{pid}/board"),
            "tag": format!("show-{pid}"),
            "image": v["preview"].as_str().or(v["url"].as_str()),
        });
        let desk = desk.clone();
        tokio::spawn(async move {
            desk.push.send_json(&payload, None).await;
        });
    }
    Ok(v)
}

/// Картинка для миниатюры `Read` в ленте.
pub fn local_image(desk: &Desk, path: &str) -> anyhow::Result<(PathBuf, String)> {
    let (src, _) = checked(path, &all_roots(desk), MAX_SHARE)?;
    let mime = mime_of(&src);
    if !RASTER.contains(&mime.as_str()) {
        bail!("Не картинка: {path}");
    }
    Ok((src, mime))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(path: &Path, w: u32, h: u32) {
        let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x * y) % 239) as u8]));
        img.save_with_format(path, image::ImageFormat::Png).unwrap();
    }

    #[test]
    fn copies_previews_and_denies_outside() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let proj = tmp.path().join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        let roots = canon([proj.clone(), crate::uploads::ensure_uploads_dir(&data, "mega").unwrap()]);
        let shot = proj.join("shot.png");
        png(&shot, 2400, 300);
        let v = share(&data, "mega", &roots, shot.to_str().unwrap(), Some("главное меню"), true).unwrap();
        assert_eq!(v["shown"], "image");
        assert_eq!(v["caption"], "главное меню");
        let url = v["url"].as_str().unwrap();
        assert!(url.starts_with("/api/claude/uploads/mega/shared/") && url.ends_with("-shot.png"), "{url}");
        let saved = PathBuf::from(v["path"].as_str().unwrap());
        assert_eq!(std::fs::read(&saved).unwrap(), std::fs::read(&shot).unwrap());
        let preview = v["preview"].as_str().unwrap();
        assert!(preview.ends_with(".preview.png"), "{preview}");
        let (pw, _) = image::image_dimensions(saved.with_file_name(format!("{}.preview.png", saved.file_stem().unwrap().to_string_lossy()))).unwrap();
        assert_eq!(pw, PREVIEW_SIDE);
        // Уже во вложениях — та же копия, без второй.
        let again = share(&data, "mega", &roots, saved.to_str().unwrap(), None, true).unwrap();
        assert_eq!(again["url"], v["url"]);
        assert_eq!(std::fs::read_dir(saved.parent().unwrap()).unwrap().count(), 2);
        // Маленький — без превью; файл; SVG — файлом; не картинка в show_image — отказ.
        let small = proj.join("s.png");
        png(&small, 10, 10);
        assert!(share(&data, "mega", &roots, small.to_str().unwrap(), None, true).unwrap()["preview"].is_null());
        std::fs::write(proj.join("a.log"), "x").unwrap();
        let f = share(&data, "mega", &roots, proj.join("a.log").to_str().unwrap(), None, false).unwrap();
        assert_eq!(f["shown"], "file");
        std::fs::write(proj.join("d.svg"), "<svg/>").unwrap();
        let s = share(&data, "mega", &roots, proj.join("d.svg").to_str().unwrap(), None, true).unwrap();
        assert_eq!(s["shown"], "file");
        assert!(format!("{:#}", share(&data, "mega", &roots, proj.join("a.log").to_str().unwrap(), None, true).unwrap_err()).contains("share_file"));
        // Вне корней, через симлинк наружу, относительный путь — отказ.
        let outside = tmp.path().join("secret.png");
        png(&outside, 4, 4);
        assert!(format!("{:#}", share(&data, "mega", &roots, outside.to_str().unwrap(), None, true).unwrap_err()).contains("вне папок"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, proj.join("link.png")).unwrap();
            assert!(share(&data, "mega", &roots, proj.join("link.png").to_str().unwrap(), None, true).is_err());
        }
        assert!(share(&data, "mega", &roots, "rel.png", None, true).is_err());
    }
}
