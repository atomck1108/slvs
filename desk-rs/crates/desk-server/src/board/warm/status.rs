use std::path::PathBuf;

use serde_json::Value;

use super::fsutil::reflink_supported;
use super::pkg::{tool_cache_dir, used_caches};

/// Карточка «Тёплая сборка»: reflink в папке кэша, общие кэши пакетов проекта.
pub fn status(desk: &crate::Desk, pid: &str) -> Value {
    let cache = desk.paths.data_dir.join("cache").join(crate::uploads::safe_segment(pid));
    let reflink = reflink_supported("cp", &cache);
    let repos: Vec<PathBuf> = crate::board::project_ctx(&desk.config(), pid).map(|c| c.repos.iter().map(|(_, p)| PathBuf::from(p)).collect()).unwrap_or_default();
    let mut caches: Vec<Value> = Vec::new();
    for r in &repos {
        for (var, pm, _) in used_caches(r) {
            if caches.iter().any(|c| c["var"] == *var) {
                continue;
            }
            let owner = desk.env.var(var).filter(|v| !v.trim().is_empty());
            caches.push(serde_json::json!({ "var": var, "manager": pm, "owner": owner.is_some(), "path": owner.or_else(|| tool_cache_dir(pm)) }));
        }
    }
    serde_json::json!({ "reflink": reflink, "cacheDir": cache.to_string_lossy(), "packageCaches": caches })
}

/// `GET /api/p/:pid/warm-status`.
async fn route_status(axum::extract::State(desk): axum::extract::State<std::sync::Arc<crate::Desk>>, axum::extract::Path(pid): axum::extract::Path<String>) -> axum::Json<Value> {
    axum::Json(tokio::task::spawn_blocking(move || status(&desk, &pid)).await.unwrap_or(Value::Null))
}

pub fn routes() -> axum::Router<crate::app::AppState> {
    axum::Router::new().route("/api/p/{pid}/warm-status", axum::routing::get(route_status))
}
