//! Issues и PR через `gh` (только чтение) — порт `github.ts`.

use std::time::Duration;

use once_cell::sync::Lazy;
use regex::Regex;
use serde::Deserialize;

use crate::git::run_cmd;
use crate::types::{GithubIssue, GithubPr};
use crate::util::TtlCache;

async fn gh<T: serde::de::DeserializeOwned>(args: &[&str]) -> anyhow::Result<T> {
    let out = run_cmd("gh", args, None, &[("GH_PROMPT_DISABLED", "1"), ("NO_COLOR", "1")], Duration::from_secs(30)).await?;
    Ok(serde_json::from_str(&out)?)
}

/// Запуск GitHub Actions (`gh run view --json`): `status` — `queued` | `in_progress` | `completed` | …
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RunView {
    pub status: String,
    pub conclusion: String,
    pub name: String,
    pub display_title: String,
    pub url: String,
}

/// Статус запуска GitHub Actions `id` в `repo` (`owner/name`) — для пунктов плана, ждущих CI.
pub async fn run_view(repo: &str, id: u64) -> anyhow::Result<RunView> {
    let id = id.to_string();
    gh(&["run", "view", &id, "-R", repo, "--json", "status,conclusion,name,displayTitle,url"]).await
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIssue {
    number: i64,
    title: String,
    state: String,
    url: String,
    #[serde(default)]
    labels: Vec<Label>,
    updated_at: String,
    #[serde(default)]
    body: Option<String>,
}

#[derive(Deserialize)]
struct Num {
    number: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPr {
    number: i64,
    title: String,
    state: String,
    url: String,
    head_ref_name: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    review_decision: Option<String>,
    updated_at: String,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    closing_issues_references: Option<Vec<Num>>,
}

static CLOSES_RE: Lazy<Regex> =
    // Как в JS: `\b` там ASCII-шный, поэтому русские слова срабатывают только после латиницы/цифры.
    Lazy::new(|| {
        Regex::new(r"(?i)(?-u:\b)(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?|закрывает|исправляет)\s+#(\d+)").unwrap()
    });

/// Номера issue из `closingIssuesReferences` и «Closes #N» в описании.
pub fn closes_of(body: &str, refs: &[i64]) -> Vec<i64> {
    let mut found: Vec<i64> = Vec::new();
    for n in refs {
        if !found.contains(n) {
            found.push(*n);
        }
    }
    for c in CLOSES_RE.captures_iter(body) {
        if let Some(n) = c.get(1).and_then(|m| m.as_str().parse().ok()) {
            if !found.contains(&n) {
                found.push(n);
            }
        }
    }
    found
}

pub struct Github {
    issues: TtlCache<Vec<GithubIssue>>,
    prs: TtlCache<Vec<GithubPr>>,
}

impl Default for Github {
    fn default() -> Self {
        Self::new()
    }
}

impl Github {
    pub fn new() -> Github {
        Github { issues: TtlCache::new(Duration::from_secs(60)), prs: TtlCache::new(Duration::from_secs(60)) }
    }

    /// Открытые issues и закрытые за последнее время (до 100).
    pub async fn list_issues(&self, repo: &str, fresh: bool) -> anyhow::Result<Vec<GithubIssue>> {
        let repo = repo.to_string();
        self.issues
            .get(
                &repo.clone(),
                || async move {
                    let raw: Vec<RawIssue> = gh(&[
                        "issue", "list", "-R", &repo, "--state", "all", "--limit", "100", "--json",
                        "number,title,state,url,labels,updatedAt,body",
                    ])
                    .await?;
                    Ok(raw
                        .into_iter()
                        .map(|i| GithubIssue {
                            number: i.number,
                            title: i.title,
                            state: i.state,
                            url: i.url,
                            labels: i.labels.into_iter().map(|l| l.name).collect(),
                            updated_at: i.updated_at,
                            body: i.body.unwrap_or_default(),
                        })
                        .collect())
                },
                fresh,
            )
            .await
    }

    /// PR всех состояний, последние 60.
    pub async fn list_prs(&self, repo: &str, fresh: bool) -> anyhow::Result<Vec<GithubPr>> {
        let repo = repo.to_string();
        self.prs
            .get(
                &repo.clone(),
                || async move {
                    let raw: Vec<RawPr> = gh(&[
                        "pr", "list", "-R", &repo, "--state", "all", "--limit", "60", "--json",
                        "number,title,state,url,headRefName,isDraft,reviewDecision,updatedAt,mergedAt,body,closingIssuesReferences",
                    ])
                    .await?;
                    Ok(raw
                        .into_iter()
                        .map(|p| {
                            let body = p.body.unwrap_or_default();
                            let refs: Vec<i64> =
                                p.closing_issues_references.unwrap_or_default().into_iter().map(|n| n.number).collect();
                            GithubPr {
                                closes: closes_of(&body, &refs),
                                number: p.number,
                                title: p.title,
                                state: p.state,
                                url: p.url,
                                branch: p.head_ref_name,
                                is_draft: p.is_draft,
                                review_decision: p.review_decision.filter(|s| !s.is_empty()),
                                updated_at: p.updated_at,
                                merged_at: p.merged_at,
                                body,
                            }
                        })
                        .collect())
                },
                fresh,
            )
            .await
    }

    pub fn clear_cache(&self) {
        self.issues.clear();
        self.prs.clear();
    }

    /// Проверка gh: авторизован ли и видит ли репозиторий.
    pub async fn status(&self, repo: &str) -> (bool, String) {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Info {
            name_with_owner: String,
            viewer_permission: String,
        }
        match gh::<Info>(&["repo", "view", repo, "--json", "nameWithOwner,viewerPermission"]).await {
            Ok(i) => (true, format!("{} ({})", i.name_with_owner, i.viewer_permission.to_lowercase())),
            Err(e) => {
                let text = format!("{e:#}");
                if text.contains("ENOENT") {
                    (false, "gh не установлен".into())
                } else {
                    let lines: Vec<&str> = text.split('\n').collect();
                    (false, lines[lines.len().saturating_sub(2)..].join(" ").trim().to_string())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_parsing() {
        assert_eq!(closes_of("Fixes #3, closes #4. Закрывает #5", &[3, 9]), vec![3, 9, 4]);
        assert!(closes_of("see #2", &[]).is_empty());
    }
}
