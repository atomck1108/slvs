use super::*;

pub const STORE_FILE: &str = "projects.json";
pub const SECRETS_FILE: &str = "project-secrets.json";
/// Секреты проекта, которые принимает страница настроек (только запись).
pub const SECRET_KEYS: [&str; 2] = ["redmineApiKey", "gitlabToken"];

pub fn store_file(data_dir: &Path) -> PathBuf {
    data_dir.join(STORE_FILE)
}

pub fn secrets_file(data_dir: &Path) -> PathBuf {
    data_dir.join(SECRETS_FILE)
}

pub use crate::util::write_atomic_private;

pub(super) fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Разобранные `projects.json` (по папке данных); перечитываются, когда файл поменялся.
static STORE: crate::util::FileCache<Option<std::sync::Arc<Value>>> = crate::util::FileCache::new();

/// Хранилище целиком: `{ "version", "migratedAt"?, "migratedFrom"?, "projects": [...] }` — общее,
/// без копии (с диска — только когда файл поменялся).
pub fn store_shared(data_dir: &Path) -> Option<std::sync::Arc<Value>> {
    STORE.get(&store_file(data_dir), |p| read_json(p).filter(|v| v["projects"].is_array()).map(std::sync::Arc::new))
}

/// Хранилище целиком, своей копией (для правки).
pub fn read_store(data_dir: &Path) -> Option<Value> {
    store_shared(data_dir).map(|s| (*s).clone())
}

/// Запись проекта `pid` из хранилища (`None` — хранилища или проекта нет).
pub fn stored_project(data_dir: &Path, pid: &str) -> Option<Value> {
    store_shared(data_dir)?["projects"].as_array()?.iter().find(|p| p["id"].as_str() == Some(pid)).cloned()
}

pub fn read_secrets(data_dir: &Path) -> Value {
    read_json(&secrets_file(data_dir)).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

pub(crate) fn save_store(data_dir: &Path, store: &Value) -> anyhow::Result<()> {
    let path = store_file(data_dir);
    let res = write_atomic_private(&path, &serde_json::to_string_pretty(store)?);
    STORE.invalidate(&path);
    res?;
    Ok(())
}

pub(super) fn save_secrets(data_dir: &Path, secrets: &Value) -> anyhow::Result<()> {
    write_atomic_private(&secrets_file(data_dir), &serde_json::to_string_pretty(secrets)?)?;
    Ok(())
}

/// Добавить в `all` секреты из `new`, которых там ещё нет (заданные раньше не затираются).
pub(super) fn merge_new_secrets(all: &mut Value, new: &Value) {
    if let (Some(all), Some(new)) = (all.as_object_mut(), new.as_object()) {
        for (k, v) in new {
            all.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
}

/// Записать один секрет проекта (например, ключ Redmine, найденный в старом месте).
pub fn set_secret(data_dir: &Path, pid: &str, name: &str, value: &str) -> anyhow::Result<()> {
    let mut secrets = read_secrets(data_dir);
    let all = secrets.as_object_mut().ok_or_else(|| anyhow::anyhow!("секреты повреждены"))?;
    all.entry(pid.to_string()).or_insert_with(|| json!({}))[name] = json!(value.trim());
    save_secrets(data_dir, &secrets)
}
