use std::path::Path;

use serde_json::{Map, Value};

use super::*;

fn read_layer(file: &Path) -> anyhow::Result<Value> {
    if !file.is_file() {
        return Ok(Value::Object(Map::new()));
    }
    let text = std::fs::read_to_string(file)?;
    serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))
}

/// Слияние слоёв как в TS: верхний уровень — замена ключей, `claude`, `projectHints`, `vault` —
/// на уровень глубже.
pub fn merge_layers(layers: &[Value]) -> Value {
    let mut acc = Map::new();
    for layer in layers {
        let Some(obj) = layer.as_object() else { continue };
        for (key, value) in obj {
            if matches!(key.as_str(), "claude" | "projectHints" | "vault") {
                let mut inner = acc.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
                if let Some(v) = value.as_object() {
                    inner.extend(v.iter().map(|(k, x)| (k.clone(), x.clone())));
                }
                acc.insert(key.clone(), Value::Object(inner));
            } else {
                acc.insert(key.clone(), value.clone());
            }
        }
    }
    // Слои, где вложенного ключа не было, всё равно дают пустой объект (как `{ ...undefined }`).
    for key in ["claude", "projectHints", "vault"] {
        acc.entry(key.to_string()).or_insert_with(|| Value::Object(Map::new()));
    }
    Value::Object(acc)
}

/// Читает три слоя и собирает конфиг.
pub fn load_config(paths: &Paths, env: &dyn Env) -> anyhow::Result<DeskConfig> {
    let merged = load_merged(paths)?;
    // Проекты — из хранилища настроек панели (при первом старте туда переносится прежний конфиг).
    if let Some(store) = crate::project_store::load_or_migrate(paths, &merged, env) {
        match build_config_with(&merged, Some(&store), env, &paths.desk_root) {
            Ok(cfg) => return Ok(cfg),
            Err(e) => tracing::error!("Настройки проектов ({}) не собрались: {e:#}; проекты — из прежнего конфига", crate::project_store::STORE_FILE),
        }
    }
    build_config(&merged, env, &paths.desk_root)
}

/// Три слоя, слитые в одно значение (без разбора).
pub fn load_merged(paths: &Paths) -> anyhow::Result<Value> {
    // Без папки панели (AppImage из меню) desk_root совпадает с DATA_DIR, и `desk.config.json` там —
    // личный слой, а не основной: основным тогда берётся встроенный конфиг (иначе пропадут проекты).
    let base_file = paths.desk_root.join("desk.config.json");
    let base = if base_file.is_file() && paths.desk_root != paths.data_dir {
        read_layer(&base_file)?
    } else if crate::project_store::clean_install(paths) {
        serde_json::from_str(CLEAN_CONFIG)?
    } else {
        serde_json::from_str(EMBEDDED_CONFIG)?
    };
    let layers = [
        base,
        read_layer(&paths.desk_root.join("desk.config.local.json"))?,
        read_layer(&paths.data_dir.join("desk.config.json"))?,
    ];
    Ok(merge_layers(&layers))
}
