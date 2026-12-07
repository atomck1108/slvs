//! Фронт: файлы `web/dist` (или вшитые) для всех путей вне API.


use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};


use super::access::percent_decode;
use super::{deny_json, AppState};

#[cfg(feature = "embed-web")]
#[derive(rust_embed::RustEmbed)]
#[folder = "../../../workspaCE/web/dist"]
struct WebDist;

fn mime_of(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().map(|e| e.to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "json" => "application/json",
        "woff2" => "font/woff2",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    }
}

fn static_response(rel: &str, data: Vec<u8>) -> Response {
    let mut res = Response::new(Body::from(data));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime_of(rel)));
    // Файлы со хэшем в имени не меняются, index.html — всегда свежий.
    let cache = if rel.starts_with("assets/") || rel.contains("/assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    // Service worker управляет всей панелью, а не только своей папкой.
    if rel == "sw.js" || rel.ends_with("/sw.js") {
        h.insert("service-worker-allowed", HeaderValue::from_static("/"));
    }
    res
}

fn decode_path(p: &str) -> String {
    percent_decode(p)
}

/// Нормализованный относительный путь внутри dist; `None` — выход за пределы.
fn inside_dist(pathname: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for seg in pathname.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

pub(super) async fn frontend(State(desk): State<AppState>, method: Method, uri: axum::http::Uri) -> Response {
    let pathname = decode_path(uri.path());
    if pathname.starts_with("/api/") {
        return deny_json(404, "Не найдено");
    }
    if method != Method::GET && method != Method::HEAD {
        return (StatusCode::NOT_FOUND, "404 Not Found").into_response();
    }
    let rel = inside_dist(&pathname).unwrap_or_default();
    #[cfg(feature = "embed-web")]
    {
        if !desk.paths.web_dist.join("index.html").is_file() {
            let file = if rel.is_empty() { None } else { WebDist::get(&rel).map(|f| (rel.clone(), f)) };
            let (name, f) = match file.or_else(|| WebDist::get("index.html").map(|f| ("index.html".to_string(), f))) {
                Some(x) => x,
                None => return (StatusCode::NOT_FOUND, "Фронт не собран: yarn build").into_response(),
            };
            return static_response(&name, f.data.into_owned());
        }
    }
    let dist = &desk.paths.web_dist;
    if !dist.exists() {
        return (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/plain; charset=UTF-8")], "Фронт не собран: yarn build").into_response();
    }
    let candidate = dist.join(&rel);
    let (name, file) = if !rel.is_empty() && candidate.is_file() { (rel, candidate) } else { ("index.html".to_string(), dist.join("index.html")) };
    match tokio::fs::read(&file).await {
        Ok(data) => static_response(&name, data),
        Err(_) => (StatusCode::NOT_FOUND, "Фронт не собран: yarn build").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dist_paths() {
        assert_eq!(inside_dist("/assets/a.js").as_deref(), Some("assets/a.js"));
        assert_eq!(inside_dist("/../etc/passwd"), None);
        assert_eq!(inside_dist("/").as_deref(), Some(""));
    }
}
