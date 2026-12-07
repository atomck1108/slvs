//! «Последняя модель»: сессия (чат, куратор, агент задачи) всегда продолжается на модели, на
//! которой работала последний раз (или которую последней выбрал для неё владелец), а не на модели
//! по умолчанию. Новый чат в проекте — на последней модели этого проекта и роли.
//!
//! `DATA_DIR/last-models.json`: по разговору CLI (`sdkSessionId`) и по проекту и роли. Пишут:
//! конец хода (модель, которая ответила), смена модели владельцем, переключение и возврат,
//! запуск сессии на явной модели. Исключение из правила — только автоматическое переключение
//! (`failover.rs`): после него «последняя» — запасная, пока возврат не подтверждён.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

const FILE: &str = "last-models.json";
const MAX_SDK: usize = 3000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub model: String,
    /// Кто выбрал: `owner`, `failover`, `return`, `turn`, `start`, `router`, `restart`.
    pub by: String,
    pub at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Data {
    by_sdk: BTreeMap<String, Entry>,
    by_scope: BTreeMap<String, Entry>,
}

pub struct LastModels {
    path: PathBuf,
    data: Mutex<Data>,
}

fn scope(project: &str, role: &str) -> String {
    format!("{project}|{role}")
}

impl LastModels {
    pub fn load(data_dir: &Path) -> LastModels {
        let path = data_dir.join(FILE);
        let data = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        LastModels { path, data: Mutex::new(data) }
    }

    fn save(&self, d: &Data) {
        let _ = crate::util::write_json_pretty(&self.path, d);
    }

    /// Запомнить модель разговора `sdk` (если известен) и проекта/роли. Пустая модель — не пишется.
    pub fn record(&self, sdk: Option<&str>, project: &str, role: &str, model: Option<&str>, by: &str) {
        let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) else { return };
        let entry = Entry { model: model.to_string(), by: by.to_string(), at: crate::util::iso_now() };
        let mut d = self.data.lock().unwrap();
        let mut changed = false;
        if let Some(sdk) = sdk.filter(|s| !s.is_empty()) {
            if d.by_sdk.get(sdk).map(|e| e.model.as_str()) != Some(model) {
                d.by_sdk.insert(sdk.to_string(), entry.clone());
                changed = true;
            }
            if d.by_sdk.len() > MAX_SDK {
                let mut by_age: Vec<(String, String)> = d.by_sdk.iter().map(|(k, e)| (e.at.clone(), k.clone())).collect();
                by_age.sort();
                for (_, k) in by_age.into_iter().take(d.by_sdk.len() - MAX_SDK) {
                    d.by_sdk.remove(&k);
                }
            }
        }
        let key = scope(project, role);
        if d.by_scope.get(&key).map(|e| e.model.as_str()) != Some(model) {
            d.by_scope.insert(key, entry);
            changed = true;
        }
        if changed {
            let snapshot = d.clone();
            drop(d);
            self.save(&snapshot);
        }
    }

    /// Последняя модель разговора CLI.
    pub fn for_sdk(&self, sdk: Option<&str>) -> Option<String> {
        let sdk = sdk.filter(|s| !s.is_empty())?;
        self.data.lock().unwrap().by_sdk.get(sdk).map(|e| e.model.clone())
    }

    /// Последняя модель проекта и роли (`default`, `curator`, `task`).
    pub fn for_scope(&self, project: &str, role: &str) -> Option<String> {
        self.data.lock().unwrap().by_scope.get(&scope(project, role)).map(|e| e.model.clone())
    }

    /// Последние модели всех проектов и ролей (без повторов): их не выкидывает отбор списка моделей.
    /// Модели отдельных разговоров сюда не входят — среди них выборы запасных, а не владельца.
    pub fn scope_models(&self) -> Vec<String> {
        let d = self.data.lock().unwrap();
        let mut out: Vec<String> = d.by_scope.values().map(|e| e.model.clone()).collect();
        out.sort();
        out.dedup();
        out
    }

    /// Владелец выбрал задаче другую модель: прежняя «последняя» её разговора больше не действует.
    pub fn forget_sdk(&self, sdk: Option<&str>) {
        let Some(sdk) = sdk.filter(|s| !s.is_empty()) else { return };
        let mut d = self.data.lock().unwrap();
        if d.by_sdk.remove(sdk).is_some() {
            let snapshot = d.clone();
            drop(d);
            self.save(&snapshot);
        }
    }
}

/// Роль сессии для «последней модели» проекта.
pub fn role_key(s: &crate::claude_api::SessionState) -> &'static str {
    crate::failover::role_of(s).key()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_by_conversation_and_scope_and_survives_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let m = LastModels::load(tmp.path());
        m.record(Some("sdk-1"), "mega", "default", Some("cursor/gpt-5"), "owner");
        m.record(None, "mega", "task", Some("opus"), "start");
        m.record(Some("sdk-1"), "mega", "default", Some(""), "turn");
        let back = LastModels::load(tmp.path());
        assert_eq!(back.for_sdk(Some("sdk-1")).as_deref(), Some("cursor/gpt-5"));
        assert_eq!(back.for_scope("mega", "default").as_deref(), Some("cursor/gpt-5"));
        assert_eq!(back.for_scope("mega", "task").as_deref(), Some("opus"));
        back.forget_sdk(Some("sdk-1"));
        assert_eq!(LastModels::load(tmp.path()).for_sdk(Some("sdk-1")), None);
    }
}
