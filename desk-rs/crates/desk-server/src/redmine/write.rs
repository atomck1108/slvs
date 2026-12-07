//! Запись в Redmine — только явные действия владельца: смена статуса задачи и создание задачи. Ничего автоматического: панель пишет сюда только по кнопке владельца или по
//! его «Подтвердить» на карточке, которую подготовил куратор или чат (`redmine_actions.rs`).
//!
//! Ошибки Redmine (422) отдаются как есть, его же словами: они называют недостающие поля. Ключ
//! уходит только в заголовке запроса на сам Redmine и в тексты ошибок не попадает.

use std::time::Duration;

use anyhow::bail;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{no_key_message, Redmine, Req};
use crate::types::IssueStatus;

/// Статусы, в которые можно перевести задачу.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AllowedStatuses {
    pub current: IssueStatus,
    pub statuses: Vec<IssueStatus>,
    /// `allowed` — Redmine сам назвал разрешённые (`include=allowed_statuses`, Redmine 5+);
    /// `all` — старый Redmine: все статусы, недопустимый переход отклонит сам Redmine.
    pub source: String,
    /// Текущий приоритет задачи.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
}

/// Приоритет задачи (`/enumerations/issue_priorities.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Priority {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub is_default: bool,
}

/// Проект Redmine (`/projects.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedmineProject {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub identifier: String,
}

/// Трекер задач (`/trackers.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tracker {
    pub id: i64,
    pub name: String,
}

/// Новая задача (`POST /issues.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewIssue {
    pub project_id: i64,
    pub subject: String,
    #[serde(default)]
    pub description: String,
    pub tracker_id: Option<i64>,
    pub priority_id: Option<i64>,
    pub parent_issue_id: Option<i64>,
    /// Поля задачи сборки владельца ([`crate::ext::NewIssueExt`]).
    #[serde(flatten)]
    pub ext: crate::ext::NewIssueExt,
}

impl NewIssue {
    pub fn payload(&self) -> Value {
        let mut i = json!({ "project_id": self.project_id, "subject": self.subject });
        if !self.description.trim().is_empty() {
            i["description"] = json!(self.description);
        }
        for (k, v) in [("tracker_id", self.tracker_id), ("priority_id", self.priority_id), ("parent_issue_id", self.parent_issue_id)] {
            if let Some(v) = v {
                i[k] = json!(v);
            }
        }
        crate::ext::new_issue_payload(&self.ext, &mut i);
        json!({ "issue": i })
    }
}

#[derive(Deserialize)]
struct RawStatus {
    id: i64,
    name: String,
    #[serde(default)]
    is_closed: Option<bool>,
}

impl From<RawStatus> for IssueStatus {
    fn from(s: RawStatus) -> IssueStatus {
        IssueStatus { id: s.id, name: s.name, is_closed: s.is_closed.unwrap_or(false) }
    }
}

/// Ошибки Redmine из тела 422: `{"errors": ["Комментарий не может быть пустым", …]}`.
pub fn redmine_errors(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let list: Vec<String> = match &v["errors"] {
        Value::Array(a) => a.iter().filter_map(|e| e.as_str().map(String::from).or_else(|| e.as_array().map(|p| p.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")))).collect(),
        Value::String(s) => vec![s.clone()],
        _ => vec![],
    };
    (!list.is_empty()).then(|| list.join("; "))
}

impl Req {
    /// PUT/POST с JSON; `Ok(тело)` при 2xx (пустое — `Null`). 422 — ошибки Redmine как есть.
    pub(super) async fn send(&self, method: reqwest::Method, path: &str, body: &Value) -> anyhow::Result<Value> {
        let Some(key) = &self.key else { bail!("{}", no_key_message(&self.searched)) };
        let res = self
            .http
            .request(method, format!("{}{}", self.url, path))
            .header("X-Redmine-API-Key", key)
            .header("Accept", "application/json")
            .json(body)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| self.net_error(e))?;
        let code = res.status().as_u16();
        let text = res.text().await.unwrap_or_default();
        match code {
            200..=299 => Ok(serde_json::from_str(&text).unwrap_or(Value::Null)),
            401 => bail!("Redmine отклонил ключ (401) на {path}: ключ из «{}» неверный", self.key_source.as_deref().unwrap_or("?")),
            403 => bail!("Redmine запретил запись (403) на {path}: у ключа нет прав на это действие в проекте задачи"),
            404 => bail!("Redmine ответил 404 на {path}: задачи нет или она не видна этому ключу"),
            422 => bail!("Redmine отклонил: {}", redmine_errors(&text).unwrap_or_else(|| text.chars().take(300).collect())),
            _ => bail!("Redmine ответил {code} на {path}: {}", text.chars().take(200).collect::<String>()),
        }
    }
}

impl Redmine {
    /// Текущий статус задачи и куда её можно перевести.
    pub async fn allowed_statuses(&self, id: i64) -> anyhow::Result<AllowedStatuses> {
        let req = self.req().await;
        #[derive(Deserialize)]
        struct Issue {
            status: RawStatus,
            #[serde(default)]
            priority: Option<Priority>,
            #[serde(default)]
            allowed_statuses: Option<Vec<RawStatus>>,
        }
        #[derive(Deserialize)]
        struct R {
            issue: Issue,
        }
        let r: R = req.get(&format!("/issues/{id}.json"), &[("include", "allowed_statuses".into())]).await?;
        let current: IssueStatus = r.issue.status.into();
        let priority = r.issue.priority;
        if let Some(list) = r.issue.allowed_statuses.filter(|l| !l.is_empty()) {
            let statuses = list.into_iter().map(IssueStatus::from).filter(|s| s.id != current.id).collect();
            return Ok(AllowedStatuses { current, statuses, source: "allowed".into(), priority });
        }
        // Redmine до 5.0 не знает `allowed_statuses`: все статусы, переход проверит сам Redmine.
        #[derive(Deserialize)]
        struct All {
            issue_statuses: Vec<RawStatus>,
        }
        let all: All = req.get("/issue_statuses.json", &[]).await?;
        let statuses = all.issue_statuses.into_iter().map(IssueStatus::from).filter(|s| s.id != current.id).collect();
        Ok(AllowedStatuses { current, statuses, source: "all".into(), priority })
    }

    /// Приоритеты задач Redmine.
    pub async fn priorities(&self) -> anyhow::Result<Vec<Priority>> {
        #[derive(Deserialize)]
        struct R {
            issue_priorities: Vec<Priority>,
        }
        let r: R = self.req().await.get("/enumerations/issue_priorities.json", &[]).await?;
        Ok(r.issue_priorities)
    }

    /// Сменить статус и/или приоритет (и, по желанию, комментарий) одним PUT. Старый Redmine
    /// молча оставляет статус при недопустимом переходе — поэтому задача перечитывается:
    /// не сменилось — ошибка словами. Возвращает (было, стало).
    pub async fn update_issue(&self, id: i64, status_id: Option<i64>, priority_id: Option<i64>, notes: Option<&str>) -> anyhow::Result<(AllowedStatuses, AllowedStatuses)> {
        if status_id.is_none() && priority_id.is_none() {
            bail!("Нечего менять: не выбраны ни статус, ни приоритет");
        }
        let before = self.allowed_statuses(id).await?;
        let status_id = status_id.filter(|s| *s != before.current.id);
        let priority_id = priority_id.filter(|p| Some(*p) != before.priority.as_ref().map(|x| x.id));
        if status_id.is_none() && priority_id.is_none() {
            bail!("Статус и приоритет уже такие");
        }
        let target = status_id.and_then(|sid| before.statuses.iter().find(|s| s.id == sid).cloned());
        if let Some(sid) = status_id {
            if before.source == "allowed" && target.is_none() {
                bail!("Переход «{}» → статус {sid} не разрешён для этой задачи (Redmine разрешает: {})", before.current.name, names(&before.statuses));
            }
        }
        let mut issue = json!({});
        if let Some(sid) = status_id {
            issue["status_id"] = json!(sid);
        }
        if let Some(pid) = priority_id {
            issue["priority_id"] = json!(pid);
        }
        if let Some(n) = notes.map(str::trim).filter(|n| !n.is_empty()) {
            issue["notes"] = json!(n);
        }
        let req = self.req().await;
        req.send(reqwest::Method::PUT, &format!("/issues/{id}.json"), &json!({ "issue": issue })).await?;
        self.clear_cache();
        let after = self.allowed_statuses(id).await?;
        if let Some(sid) = status_id {
            if after.current.id != sid {
                bail!(
                    "Redmine не сменил статус: переход «{}» → «{}» не разрешён для вашей роли или задачи (статус остался «{}»)",
                    before.current.name,
                    target.map(|t| t.name).unwrap_or_else(|| sid.to_string()),
                    after.current.name
                );
            }
        }
        if let Some(pid) = priority_id {
            if after.priority.as_ref().map(|p| p.id) != Some(pid) {
                bail!(
                    "Redmine не сменил приоритет (остался «{}»): у вашей роли нет права менять приоритет этой задачи",
                    after.priority.as_ref().map(|p| p.name.as_str()).unwrap_or("?")
                );
            }
        }
        Ok((before, after))
    }

    /// Сменить только статус: (было, стало).
    pub async fn set_status(&self, id: i64, status_id: i64, notes: Option<&str>) -> anyhow::Result<(IssueStatus, IssueStatus)> {
        let (b, a) = self.update_issue(id, Some(status_id), None, notes).await?;
        Ok((b.current, a.current))
    }

    /// Проекты Redmine, видимые ключу.
    pub async fn projects(&self) -> anyhow::Result<Vec<RedmineProject>> {
        #[derive(Deserialize)]
        struct R {
            projects: Vec<RedmineProject>,
        }
        let r: R = self.req().await.get("/projects.json", &[("limit", "100".into())]).await?;
        Ok(r.projects)
    }

    /// Трекеры задач.
    pub async fn trackers(&self) -> anyhow::Result<Vec<Tracker>> {
        #[derive(Deserialize)]
        struct R {
            trackers: Vec<Tracker>,
        }
        let r: R = self.req().await.get("/trackers.json", &[]).await?;
        Ok(r.trackers)
    }

    /// Числовой id проекта, в котором лежит задача.
    pub async fn issue_project(&self, id: i64) -> anyhow::Result<i64> {
        let v: Value = self.req().await.get(&format!("/issues/{id}.json"), &[]).await?;
        v["issue"]["project"]["id"].as_i64().ok_or_else(|| anyhow::anyhow!("Redmine не назвал проект задачи #{id}"))
    }

    /// Создать задачу; её номер. Ответ без номера — ошибка словами (не создавать повторно вслепую).
    pub async fn create_issue(&self, n: &NewIssue) -> anyhow::Result<i64> {
        let req = self.req().await;
        let v = req.send(reqwest::Method::POST, "/issues.json", &n.payload()).await?;
        self.clear_cache();
        v["issue"]["id"].as_i64().ok_or_else(|| anyhow::anyhow!("Redmine ответил «принято», но номер новой задачи не вернул. Проверьте проект в Redmine, прежде чем создавать ещё раз, — иначе задача задвоится."))
    }
}

fn names(list: &[IssueStatus]) -> String {
    if list.is_empty() {
        return "ни одного".into();
    }
    list.iter().map(|s| format!("«{}»", s.name)).collect::<Vec<_>>().join(", ")
}
