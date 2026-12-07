use std::collections::HashMap;

use serde::Deserialize;

use super::provider::{provider_of, sort_models};
use super::{ModelEntry, RawModel};
use crate::config::ModelOption;

/// Учётка из `/v0/management/auth-files` (нужные поля).
#[derive(Debug, Clone, Deserialize, Default)]
pub struct AuthFile {
    pub id: Option<String>,
    pub name: Option<String>,
    pub provider: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub label: Option<String>,
    pub email: Option<String>,
    pub disabled: Option<bool>,
    pub unavailable: Option<bool>,
    pub status: Option<String>,
}

impl AuthFile {
    pub(super) fn key(&self) -> Option<String> {
        self.name.clone().or_else(|| self.id.clone()).filter(|s| !s.is_empty())
    }
    fn label(&self) -> String {
        [&self.label, &self.email, &self.name, &self.id]
            .into_iter()
            .flatten()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_default()
    }
    fn provider(&self) -> Option<&str> {
        self.provider.as_deref().or(self.kind.as_deref()).filter(|s| !s.is_empty())
    }
    fn usable(&self) -> bool {
        !self.disabled.unwrap_or(false)
            && !self.unavailable.unwrap_or(false)
            && !matches!(self.status.as_deref(), Some("disabled" | "error"))
    }
}

fn entry(id: &str, label: Option<String>, provider: &str, owned_by: Option<String>, source: &str) -> ModelEntry {
    ModelEntry { id: id.to_string(), label, provider: provider.into(), owned_by, accounts: vec![], available: true, source: source.into(), exhausted: None }
}

/// Сборка списка: модели CLIProxy, учётки с их моделями, модели из конфига. Алиасов Claude Code
/// (`opus`, `sonnet`, `haiku`) здесь нет: их добавляли, когда в CLIProxy нет моделей Claude, —
/// именно тогда они и не работают (сессии идут через CLIProxy), а на чистой установке путали.
pub fn merge(proxy: &[RawModel], accounts: &[(AuthFile, Vec<RawModel>)], extra: &[ModelOption]) -> Vec<ModelEntry> {
    let mut out: Vec<ModelEntry> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut put = |entry: ModelEntry, out: &mut Vec<ModelEntry>| -> usize {
        if let Some(&i) = index.get(&entry.id) {
            return i;
        }
        index.insert(entry.id.clone(), out.len());
        out.push(entry);
        out.len() - 1
    };
    for m in proxy {
        put(entry(&m.id, m.display_name.clone(), provider_of(&m.id, m.owned_by.as_deref(), None), m.owned_by.clone(), "proxy"), &mut out);
    }
    // Модели, о которых известны учётки: доступна, если хотя бы одна учётка рабочая.
    let mut seen: HashMap<usize, bool> = HashMap::new();
    for (file, models) in accounts {
        let (label, usable) = (file.label(), file.usable());
        for m in models {
            let owned_by = m.owned_by.clone().or_else(|| file.provider().map(String::from));
            let i = put(entry(&m.id, m.display_name.clone(), provider_of(&m.id, m.owned_by.as_deref(), file.provider()), owned_by, "proxy"), &mut out);
            let e = &mut out[i];
            if e.label.is_none() {
                e.label = m.display_name.clone();
            }
            if !label.is_empty() && !e.accounts.contains(&label) {
                e.accounts.push(label.clone());
            }
            *seen.entry(i).or_insert(false) |= usable;
        }
    }
    for (i, usable) in seen {
        out[i].available = usable;
    }
    for m in extra {
        let i = put(entry(&m.id, None, provider_of(&m.id, None, None), None, "config"), &mut out);
        if m.label.is_some() {
            out[i].label = m.label.clone();
        }
    }
    sort_models(&mut out);
    out
}
