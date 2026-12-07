use std::collections::HashMap;
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde::Deserialize;

use crate::types::{Attachment, Journal, RedmineIssue, RedmineIssueDetail};

use super::model::{describe_change, Named, RawAttachment, RawIssue};
use super::req::fetch_failed;
use super::Redmine;

impl Redmine {
    pub async fn current_user(&self) -> anyhow::Result<(i64, String)> {
        let req = self.req().await;
        self.user_cache
            .get(
                "me",
                || async move {
                    #[derive(Deserialize)]
                    struct U {
                        id: i64,
                        firstname: String,
                        lastname: String,
                    }
                    #[derive(Deserialize)]
                    struct R {
                        user: U,
                    }
                    let r: R = req.get("/users/current.json", &[]).await?;
                    Ok((r.user.id, format!("{} {}", r.user.firstname, r.user.lastname).trim().to_string()))
                },
                false,
            )
            .await
    }

    async fn status_names(&self) -> anyhow::Result<HashMap<String, String>> {
        let req = self.req().await;
        self.status_cache
            .get(
                "all",
                || async move {
                    #[derive(Deserialize)]
                    struct R {
                        issue_statuses: Vec<Named>,
                    }
                    let r: R = req.get("/issue_statuses.json", &[]).await?;
                    Ok(r.issue_statuses.into_iter().map(|s| (s.id.to_string(), s.name)).collect())
                },
                false,
            )
            .await
    }

    /// Открытые задачи, назначенные на текущего пользователя.
    pub async fn my_open_issues(&self, fresh: bool) -> anyhow::Result<Vec<RedmineIssue>> {
        let req = self.req().await;
        self.list_cache
            .get(
                "mine",
                || async move {
                    #[derive(Deserialize)]
                    struct Page {
                        issues: Vec<RawIssue>,
                        total_count: i64,
                    }
                    let mut issues = Vec::new();
                    let mut offset = 0;
                    loop {
                        let page: Page = req
                            .get(
                                "/issues.json",
                                &[
                                    ("assigned_to_id", "me".into()),
                                    ("status_id", "open".into()),
                                    ("sort", "updated_on:desc".into()),
                                    ("limit", "100".into()),
                                    ("offset", offset.to_string()),
                                ],
                            )
                            .await?;
                        issues.extend(page.issues.iter().map(|r| req.to_issue(r)));
                        if offset + 100 >= page.total_count {
                            break;
                        }
                        offset += 100;
                    }
                    Ok(issues)
                },
                fresh,
            )
            .await
    }

    /// Задачи по номерам, в любом статусе.
    pub async fn issues_by_ids(&self, ids: &[i64], fresh: bool) -> anyhow::Result<Vec<RedmineIssue>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let mut sorted: Vec<i64> = ids.to_vec();
        sorted.sort();
        sorted.dedup();
        let key = format!("ids:{}", join_ids(&sorted));
        let req = self.req().await;
        self.list_cache
            .get(
                &key,
                || async move {
                    #[derive(Deserialize)]
                    struct Page {
                        issues: Vec<RawIssue>,
                    }
                    let mut issues = Vec::new();
                    for chunk in sorted.chunks(50) {
                        let list = join_ids(chunk);
                        let page: Page = req
                            .get(
                                "/issues.json",
                                &[("issue_id", list), ("status_id", "*".into()), ("limit", "100".into())],
                            )
                            .await?;
                        issues.extend(page.issues.iter().map(|r| req.to_issue(r)));
                    }
                    Ok(issues)
                },
                fresh,
            )
            .await
    }

    pub async fn issue_detail(&self, id: i64, fresh: bool) -> anyhow::Result<RedmineIssueDetail> {
        let req = self.req().await;
        let statuses = self.status_names().await.unwrap_or_default();
        self.detail_cache
            .get(
                &id.to_string(),
                || async move {
                    #[derive(Deserialize)]
                    struct R {
                        issue: RawIssue,
                    }
                    let r: R = req
                        .get(&format!("/issues/{id}.json"), &[("include", "journals,attachments".into())])
                        .await?;
                    let raw = r.issue;
                    let fields: HashMap<String, String> =
                        raw.custom_fields.iter().map(|f| (f.id.to_string(), f.name.clone())).collect();
                    let issue = req.to_issue(&raw);
                    let journals = raw
                        .journals
                        .into_iter()
                        .map(|j| {
                            let mut changes: Vec<String> = Vec::new();
                            for d in &j.details {
                                let c = describe_change(d, &statuses, &fields);
                                if !changes.contains(&c) {
                                    changes.push(c);
                                }
                            }
                            Journal { id: j.id, user: j.user.name, created_on: j.created_on, notes: j.notes.unwrap_or_default(), changes }
                        })
                        .filter(|j| !j.notes.is_empty() || !j.changes.is_empty())
                        .collect();
                    let attachments = raw
                        .attachments
                        .into_iter()
                        .map(|a| Attachment {
                            id: a.id,
                            filename: a.filename,
                            size: a.filesize,
                            content_type: a.content_type.unwrap_or_else(|| "application/octet-stream".into()),
                            author: a.author.name,
                            created_on: a.created_on,
                        })
                        .collect();
                    Ok(RedmineIssueDetail { issue, description: raw.description.unwrap_or_default(), journals, attachments })
                },
                fresh,
            )
            .await
    }

    /// Скачивает вложение с ключом пользователя (ключ уходит только на сам Redmine).
    pub async fn fetch_attachment(&self, id: i64) -> anyhow::Result<reqwest::Response> {
        let req = self.req().await;
        let Some(key) = req.key.as_deref() else { bail!("Нет ключа Redmine") };
        #[derive(Deserialize)]
        struct R {
            attachment: RawAttachment,
        }
        let meta: R = req.get(&format!("/attachments/{id}.json"), &[]).await?;
        let content = url::Url::parse(&meta.attachment.content_url)?;
        let own = url::Url::parse(&req.url)?;
        if content.origin() != own.origin() {
            return Err(anyhow!("Вложение вне Redmine"));
        }
        self.http
            .get(content)
            .header("X-Redmine-API-Key", key)
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .map_err(fetch_failed)
    }
}

/// Номера задач через запятую.
fn join_ids(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}
