use std::time::Duration;

use anyhow::{anyhow, bail};

use crate::types::{IssueStatus, RedmineIssue};

use super::model::{stage_of_status, RawIssue};

#[derive(Clone)]
pub(super) struct Req {
    pub(super) url: String,
    pub(super) key: Option<String>,
    pub(super) key_source: Option<String>,
    pub(super) searched: Vec<String>,
    pub(super) http: reqwest::Client,
}

pub(super) const NO_URL: &str = "Не задан адрес Redmine. Впиши его в настройках проекта (⚙ → Redmine → Адрес) или в REDMINE_URL.";

/// Ключа нет: где искали и куда положить.
pub(super) fn no_key_message(searched: &[String]) -> String {
    format!(
        "Не задан ключ Redmine. Впиши его в настройках проекта (⚙ → Redmine → Ключ API) и нажми «Проверить». Искал: {}",
        searched.join("; ")
    )
}

impl Req {
    pub(super) async fn get<T: serde::de::DeserializeOwned>(&self, path: &str, params: &[(&str, String)]) -> anyhow::Result<T> {
        let key = self.api_key()?;
        let res = self
            .http
            .get(format!("{}{}", self.url, path))
            .query(params)
            .header("X-Redmine-API-Key", key)
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| self.net_error(e))?;
        let code = res.status().as_u16();
        if code == 401 || code == 403 {
            bail!("Redmine отклонил ключ ({code}) на {path}: ключ из «{}» неверный или без доступа к API", self.key_source.as_deref().unwrap_or("?"));
        }
        if !res.status().is_success() {
            bail!("Redmine ответил {code} на {path}");
        }
        Ok(res.json().await?)
    }

    /// Ключ для запроса: адрес и ключ должны быть заданы.
    pub(super) fn api_key(&self) -> anyhow::Result<&str> {
        self.require_url()?;
        self.key.as_deref().ok_or_else(|| anyhow!("{}", no_key_message(&self.searched)))
    }

    /// Адреса нет ни в проекте, ни в `REDMINE_URL` (по умолчанию он не задан).
    pub(super) fn require_url(&self) -> anyhow::Result<()> {
        if self.url.is_empty() {
            bail!("{NO_URL}");
        }
        Ok(())
    }

    pub(super) fn net_error(&self, e: reqwest::Error) -> anyhow::Error {
        if e.is_timeout() {
            return anyhow!("Redmine не ответил за 20 с ({}): нет сети или VPN?", self.url);
        }
        let short = fetch_failed(e);
        anyhow!("Нет связи с Redmine ({}): {short}", self.url)
    }

    fn issue_url(&self, id: i64) -> String {
        format!("{}/issues/{}", self.url, id)
    }

    pub(super) fn to_issue(&self, raw: &RawIssue) -> RedmineIssue {
        let is_closed = raw.status.is_closed.unwrap_or(false);
        let vectors = raw
            .custom_fields
            .iter()
            .find(|f| f.name == "Вектор")
            .map(|f| match &f.value {
                serde_json::Value::String(s) if !s.is_empty() => vec![s.clone()],
                serde_json::Value::Array(a) => {
                    a.iter().filter_map(|x| x.as_str()).filter(|s| !s.is_empty()).map(String::from).collect()
                }
                _ => vec![],
            })
            .unwrap_or_default();
        RedmineIssue {
            id: raw.id,
            url: self.issue_url(raw.id),
            subject: raw.subject.clone(),
            tracker: raw.tracker.name.clone(),
            status: IssueStatus { id: raw.status.id, name: raw.status.name.clone(), is_closed },
            stage: stage_of_status(&raw.status.name, is_closed),
            priority: raw.priority.name.clone(),
            project: raw.project.name.clone(),
            author: raw.author.name.clone(),
            assigned_to: raw.assigned_to.as_ref().map(|a| a.name.clone()),
            vectors,
            created_on: raw.created_on.clone(),
            updated_on: raw.updated_on.clone(),
            ext: crate::ext::issue_ext(&raw.ext),
        }
    }
}

/// Ошибка сети коротко, как `fetch failed` у Node, плюс корневая причина.
pub fn fetch_failed(e: reqwest::Error) -> anyhow::Error {
    if e.is_timeout() {
        return anyhow!("The operation was aborted due to timeout");
    }
    let mut cause: &dyn std::error::Error = &e;
    while let Some(next) = cause.source() {
        cause = next;
    }
    anyhow!("fetch failed ({cause})")
}
