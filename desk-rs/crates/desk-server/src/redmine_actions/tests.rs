//! Статус, приоритет и новые задачи Redmine (подменный HTTP-сервер Redmine): разрешённые статусы и
//! смена, текст — только карточка и запись после «Подтвердить», ключ нигде не светится.

use std::sync::{Arc, Mutex};

use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::IntoResponse;
use serde_json::{json, Value};

use super::*;
use crate::approvals::ApprovalKind;
use crate::board::tests::{env_conf, settle, Env};
use crate::board::{Caller, Role};

const KEY: &str = "k-secret-redmine-write-key";
const ID: i64 = 12351;
const PID: &str = "mega";

#[derive(Default)]
struct St {
    /// Redmine 5+: отдаёт `allowed_statuses`.
    modern: bool,
    status: i64,
    puts: Vec<Value>,
    /// Тела `POST /issues.json`.
    new_issues: Vec<Value>,
    /// Ключ пришёл неверный — 401.
    bad_key: bool,
    /// Приоритет задачи (id из PRIORITIES; 0 — «Нормальный»).
    priority: i64,
    /// Роли нельзя менять приоритет: Redmine молча оставляет прежний.
    priority_locked: bool,
}

#[derive(Clone, Default)]
struct FakeRedmine(Arc<Mutex<St>>);

const PRIORITIES: [(i64, &str); 3] = [(3, "Нормальный"), (4, "Высокий"), (5, "Срочный")];

fn priority_json(id: i64) -> Value {
    let (id, name) = PRIORITIES.iter().find(|p| p.0 == id).copied().unwrap_or(PRIORITIES[0]);
    json!({ "id": id, "name": name })
}

const STATUSES: [(i64, &str, bool); 4] = [(1, "Новая", false), (2, "В работе", false), (3, "На проверке", false), (5, "Закрыта", true)];

fn status_json(id: i64) -> Value {
    let (id, name, closed) = STATUSES.iter().find(|s| s.0 == id).copied().unwrap();
    json!({ "id": id, "name": name, "is_closed": closed })
}

/// Переходы роли: из «В работе» — только в «На проверке», из «На проверке» — в «В работе» и «Закрыта».
fn transitions(from: i64) -> Vec<i64> {
    match from {
        1 => vec![2],
        2 => vec![3],
        3 => vec![2, 5],
        _ => vec![],
    }
}

impl FakeRedmine {
    async fn start(modern: bool) -> (FakeRedmine, String) {
        let f = FakeRedmine(Arc::new(Mutex::new(St { modern, status: 2, priority: 3, ..St::default() })));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let st = f.clone();
        let app = axum::Router::new().fallback(move |method: Method, uri: Uri, headers: HeaderMap, body: axum::body::Bytes| {
            let st = st.clone();
            async move { st.handle(method, uri, headers, body) }
        });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (f, base)
    }

    fn handle(&self, method: Method, uri: Uri, headers: HeaderMap, body: axum::body::Bytes) -> axum::response::Response {
        let mut s = self.0.lock().unwrap();
        if s.bad_key || headers.get("x-redmine-api-key").and_then(|v| v.to_str().ok()) != Some(KEY) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let q = uri.query().unwrap_or("");
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        match (method.as_str(), uri.path()) {
            ("GET", "/users/current.json") => axum::Json(json!({ "user": { "id": 7, "firstname": "Иван", "lastname": "Б" } })).into_response(),
            ("GET", "/issue_statuses.json") => axum::Json(json!({ "issue_statuses": STATUSES.iter().map(|x| status_json(x.0)).collect::<Vec<_>>() })).into_response(),
            ("GET", p) if p == format!("/issues/{ID}.json") => {
                let mut issue = json!({
                    "id": ID, "project": { "id": 1, "name": "Acme" }, "tracker": { "id": 2, "name": "Фича" },
                    "status": status_json(s.status), "priority": priority_json(s.priority),
                    "author": { "id": 4, "name": "Аня" }, "subject": "Кнопка оплаты", "description": "Сделать кнопку.",
                    "custom_fields": [], "created_on": "2026-11-01T10:00:00Z", "updated_on": "2026-11-10T10:00:00Z",
                    "journals": [], "attachments": []
                });
                if s.modern && q.contains("allowed_statuses") {
                    let mut list = vec![status_json(s.status)];
                    list.extend(transitions(s.status).into_iter().map(status_json));
                    issue["allowed_statuses"] = Value::Array(list);
                }
                axum::Json(json!({ "issue": issue })).into_response()
            }
            ("PUT", p) if p == format!("/issues/{ID}.json") => {
                s.puts.push(body.clone());
                if let Some(p) = body["issue"]["priority_id"].as_i64() {
                    if !s.priority_locked {
                        s.priority = p;
                    }
                }
                let to = body["issue"]["status_id"].as_i64().unwrap_or(s.status);
                // Как Redmine: недопустимый переход молча не применяется.
                if transitions(s.status).contains(&to) {
                    s.status = to;
                }
                StatusCode::NO_CONTENT.into_response()
            }
            ("GET", "/projects.json") => axum::Json(json!({ "projects": [{ "id": 1, "name": "Acme", "identifier": "acme" }, { "id": 2, "name": "Мобайл", "identifier": "mobile" }] })).into_response(),
            ("GET", "/trackers.json") => axum::Json(json!({ "trackers": [{ "id": 1, "name": "Баг" }, { "id": 2, "name": "Фича" }] })).into_response(),
            ("POST", "/issues.json") => {
                if body["issue"]["subject"].as_str().is_none_or(str::is_empty) {
                    return (StatusCode::UNPROCESSABLE_ENTITY, axum::Json(json!({ "errors": ["Тема не может быть пустым"] }))).into_response();
                }
                s.new_issues.push(body.clone());
                (StatusCode::CREATED, axum::Json(json!({ "issue": { "id": 5000 + s.new_issues.len() as i64 } }))).into_response()
            }
            ("GET", "/enumerations/issue_priorities.json") => axum::Json(json!({ "issue_priorities": PRIORITIES.iter().map(|p| json!({ "id": p.0, "name": p.1, "is_default": p.0 == 3 })).collect::<Vec<_>>() })).into_response(),
            _ => StatusCode::NOT_FOUND.into_response(),
        }
    }
}

/// Mega: свой Redmine (подменный) и своя доска. `settings` — запись проекта.
fn env(base: &str, settings: Value) -> Env {
    let e = env_conf("ask", 3, json!({}), json!({ "redmine": { "url": base } }), json!({}), json!({ "redmineUrl": base, "redmineApiKey": KEY }));
    e.desk.redmine_for(PID).expect("Redmine у Mega").set_config_key(Some(KEY.into()));
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    let mut entry = json!({ "id": PID, "name": "Mega" });
    for (k, v) in settings.as_object().cloned().unwrap_or_default() {
        entry[k] = v;
    }
    std::fs::write(dir.join("projects.json"), json!({ "version": 1, "projects": [entry] }).to_string()).unwrap();
    e
}

async fn serve(d: &Arc<crate::Desk>) -> String {
    crate::board::redmine_store_tests::serve(d).await
}

async fn post(base: &str, path: &str, body: Value) -> (u16, Value) {
    let r = reqwest::Client::new().post(format!("{base}{path}")).header("origin", "http://localhost:5173").json(&body).send().await.unwrap();
    let code = r.status().as_u16();
    (code, r.json().await.unwrap_or(Value::Null))
}

async fn get_json(base: &str, path: &str) -> (u16, Value) {
    let r = reqwest::Client::new().get(format!("{base}{path}")).send().await.unwrap();
    let code = r.status().as_u16();
    (code, r.json().await.unwrap_or(Value::Null))
}

// ---------- статус ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn allowed_statuses_and_change_with_readable_errors() {
    // Redmine 5+: разрешённые переходы от самого Redmine.
    let (f, base) = FakeRedmine::start(true).await;
    let e = env(&base, json!({}));
    let web = serve(&e.desk).await;
    let (code, v) = get_json(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/statuses")).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["source"], "allowed");
    assert_eq!(v["current"]["name"], "В работе");
    assert_eq!(v["statuses"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect::<Vec<_>>(), vec!["На проверке"]);
    // Недопустимый переход — отказ словами, без запроса в Redmine.
    let (code, v) = post(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/status"), json!({ "statusId": 5 })).await;
    assert_eq!(code, 400);
    assert!(v["error"].as_str().unwrap().contains("не разрешён") && v["error"].as_str().unwrap().contains("«На проверке»"), "{v}");
    assert!(f.0.lock().unwrap().puts.is_empty());
    // Разрешённый — со комментарием.
    let (code, v) = post(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/status"), json!({ "statusId": 3, "notes": "Готово к проверке" })).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["text"], format!("#{ID}: статус В работе → На проверке"));
    assert_eq!(f.0.lock().unwrap().puts[0], json!({ "issue": { "status_id": 3, "notes": "Готово к проверке" } }));

    // Старый Redmine: все статусы; недопустимый переход он молча не применяет — панель говорит прямо.
    let (f, base) = FakeRedmine::start(false).await;
    let e = env(&base, json!({}));
    let r = e.desk.redmine_for(PID).unwrap();
    let a = r.allowed_statuses(ID).await.unwrap();
    assert_eq!(a.source, "all");
    assert_eq!(a.statuses.len(), 3, "все, кроме текущего");
    let err = set_status(&e.desk, PID, ID, Some(5), None, None, "ui").await.unwrap_err().to_string();
    assert!(err.contains("Redmine не сменил статус") && err.contains("«В работе» → «Закрыта»"), "{err}");
    assert_eq!(f.0.lock().unwrap().puts.len(), 1);
}

// ---------- текст: только карточка ----------

async fn tool(e: &Env, role: Role, name: &str, args: Value) -> anyhow::Result<Value> {
    crate::board::mcp::call(&e.desk, &Caller { project: PID.into(), role, chat: None }, name, &args).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_tools_make_cards_and_post_only_after_confirm() {
    let (f, base) = FakeRedmine::start(true).await;
    let e = env(&base, json!({}));
    let d = e.desk.clone();
    let web = serve(&d).await;
    let mut n = crate::board::tests::new_task("Кнопка");
    n.redmine = Some(ID);
    let t = crate::board::engine::create_task(&d, PID, n).await.unwrap();
    settle().await;
    // Инструменты есть у куратора и чата, у агента задачи — нет.
    let names = |role: Role| async { crate::board::mcp::handle(&d, &Caller { project: PID.into(), role, chat: None }, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await.unwrap()["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>() };
    assert!(names(Role::Curator).await.contains(&TOOL_STATUS.to_string()) && names(Role::Chat).await.contains(&TOOL_STATUS.to_string()));
    assert!(!names(Role::Task(t.id.clone())).await.contains(&TOOL_STATUS.to_string()));
    assert!(tool(&e, Role::Task(t.id.clone()), TOOL_STATUS, json!({ "issue": ID, "status": 3 })).await.is_err());

    // Статус из чата: недопустимый переход — отказ словами; карточка «A → B», в Redmine — ничего.
    let err = tool(&e, Role::Chat, TOOL_STATUS, json!({ "issue": ID, "status": "Закрыта" })).await.unwrap_err().to_string();
    assert!(err.contains("только в: «На проверке»"), "{err}");
    let r = tool(&e, Role::Chat, TOOL_STATUS, json!({ "issue": ID, "status": "на проверке" })).await.unwrap();
    assert_eq!(r["posted"], false);
    assert!(f.0.lock().unwrap().puts.is_empty(), "текст сам не пишет");
    let card = d.approvals.pending().into_iter().find(|a| a.kind == ApprovalKind::Redmine).expect("карточка владельцу");
    assert_eq!(card.summary, format!("Сменить #{ID}: статус В работе → На проверке"));
    assert!(card.url.contains(&format!("redmineDraft={}", card.id)), "«Изменить» открывает диалог: {}", card.url);
    // «Изменить»: черновик для диалога.
    let (code, draft) = get_json(&web, &format!("/api/redmine/drafts/{}", card.id)).await;
    assert_eq!((code, draft["action"]["kind"].as_str()), (200, Some("status")));
    // «Отмена» — ничего.
    let (_, v) = post(&web, &format!("/api/approvals/{}/decide", card.id), json!({ "decision": "deny" })).await;
    assert_eq!(v["state"], "denied");
    assert!(f.0.lock().unwrap().puts.is_empty());
    // Ещё раз и «Подтвердить» — запись, карточка закрыта, журнал задачи и метрики.
    tool(&e, Role::Curator, TOOL_STATUS, json!({ "issue": ID, "status": 3, "notes": "на ревью" })).await.unwrap();
    let card = d.approvals.pending().into_iter().find(|a| a.kind == ApprovalKind::Redmine).unwrap();
    let (code, v) = post(&web, &format!("/api/approvals/{}/decide", card.id), json!({ "decision": "allow" })).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["state"], "allowed");
    assert_eq!(f.0.lock().unwrap().status, 3);
    assert_eq!(f.0.lock().unwrap().puts.len(), 1);
    let hist = d.board.task(PID, &t.id).unwrap().history;
    assert!(hist.iter().any(|h| h.kind == "redmine" && h.text.contains("статус В работе → На проверке") && h.text.contains("подтвердил карточку")), "{hist:?}");
    assert!(d.board.metrics.snapshot(PID).iter().any(|r| matches!(&r.ev, crate::board::metrics::Ev::Redmine { action, .. } if action == "status")));
    let (_, again) = post(&web, &format!("/api/approvals/{}/decide", card.id), json!({ "decision": "allow" })).await;
    assert_eq!(again["already"], true, "второе нажатие ничего не пишет");
    assert_eq!(f.0.lock().unwrap().puts.len(), 1);
    // Диалог после «Изменить» записал сам — карточка закрывается.
    tool(&e, Role::Curator, TOOL_STATUS, json!({ "issue": ID, "status": "Закрыта" })).await.unwrap();
    let card = d.approvals.pending().into_iter().find(|a| a.kind == ApprovalKind::Redmine).unwrap();
    let (code, _) = post(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/status"), json!({ "statusId": 2, "draft": card.id })).await;
    assert_eq!(code, 200);
    assert!(d.approvals.pending().iter().all(|a| a.kind != ApprovalKind::Redmine));
    assert_eq!(f.0.lock().unwrap().status, 2, "ушло то, что владелец поправил");
}

// ---------- ключ ----------

fn files_text(dir: &std::path::Path, out: &mut String) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            files_text(&p, out);
        } else if !p.to_string_lossy().contains("secrets") {
            out.push_str(&std::fs::read_to_string(&p).unwrap_or_default());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn key_never_in_responses_logs_or_files() {
    let (f, base) = FakeRedmine::start(true).await;
    let e = env(&base, json!({}));
    let d = e.desk.clone();
    let web = serve(&d).await;
    let mut n = crate::board::tests::new_task("Кнопка");
    n.redmine = Some(ID);
    crate::board::engine::create_task(&d, PID, n).await.unwrap();
    let mut seen = String::new();
    seen.push_str(&get_json(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/statuses")).await.1.to_string());
    seen.push_str(&post(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/status"), json!({ "statusId": 3, "notes": "c" })).await.1.to_string());
    seen.push_str(&tool(&e, Role::Curator, TOOL_STATUS, json!({ "issue": ID, "status": "В работе" })).await.unwrap().to_string());
    seen.push_str(&get_json(&web, "/api/approvals").await.1.to_string());
    // Ключ отклонён: ошибка называет источник, но не значение.
    f.0.lock().unwrap().bad_key = true;
    let (code, v) = post(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/status"), json!({ "statusId": 2 })).await;
    assert_ne!(code, 200);
    assert!(v["error"].as_str().unwrap().contains("401"), "{v}");
    seen.push_str(&v.to_string());
    seen.push_str(&serde_json::to_string(&*d.board.get(PID)).unwrap());
    files_text(&d.paths.data_dir, &mut seen);
    assert!(!seen.is_empty());
    assert!(!seen.contains(KEY), "ключ Redmine попал в ответ, журнал или файл");
}

// ---------- приоритет ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn priority_change_from_dialog_and_text_card() {
    let (f, base) = FakeRedmine::start(true).await;
    let e = env(&base, json!({}));
    let d = e.desk.clone();
    let web = serve(&d).await;
    // Окно смены статуса получает текущий приоритет и список приоритетов.
    let (code, v) = get_json(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/statuses")).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["priority"]["name"], "Нормальный");
    assert_eq!(v["priorities"].as_array().unwrap().len(), 3);
    // Только приоритет — статус не трогается.
    let (code, v) = post(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/status"), json!({ "priorityId": 4 })).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["text"], format!("#{ID}: приоритет Нормальный → Высокий"));
    assert_eq!(f.0.lock().unwrap().puts[0], json!({ "issue": { "priority_id": 4 } }));
    assert_eq!(f.0.lock().unwrap().status, 2);
    // Статус и приоритет одним запросом.
    let (code, v) = post(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/status"), json!({ "statusId": 3, "priorityId": 5 })).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["text"], format!("#{ID}: статус В работе → На проверке, приоритет Высокий → Срочный"));
    assert_eq!(f.0.lock().unwrap().puts[1], json!({ "issue": { "status_id": 3, "priority_id": 5 } }));
    // Ничего не выбрано — 400; роль без права — ошибка словами, а не «готово».
    let (code, _) = post(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/status"), json!({ "notes": "x" })).await;
    assert_eq!(code, 400);
    f.0.lock().unwrap().priority_locked = true;
    let (code, v) = post(&web, &format!("/api/p/{PID}/redmine/issues/{ID}/status"), json!({ "priorityId": 3 })).await;
    assert_eq!(code, 400);
    assert!(v["error"].as_str().unwrap().contains("не сменил приоритет"), "{v}");
    f.0.lock().unwrap().priority_locked = false;
    // Текст: приоритет по названию — карточка, без записи до «Подтвердить».
    let puts = f.0.lock().unwrap().puts.len();
    tool(&e, Role::Chat, TOOL_STATUS, json!({ "issue": ID, "priority": "высокий" })).await.unwrap();
    let card = d.approvals.pending().into_iter().find(|a| a.kind == ApprovalKind::Redmine).unwrap();
    assert_eq!(card.summary, format!("Сменить #{ID}: приоритет Срочный → Высокий"));
    assert_eq!(f.0.lock().unwrap().puts.len(), puts, "текст сам не пишет");
    post(&web, &format!("/api/approvals/{}/decide", card.id), json!({ "decision": "allow" })).await;
    assert_eq!(f.0.lock().unwrap().priority, 4);
    let err = tool(&e, Role::Chat, TOOL_STATUS, json!({ "issue": ID, "priority": "Космический" })).await.unwrap_err().to_string();
    assert!(err.contains("Нет такого приоритета") && err.contains("«Срочный»"), "{err}");
}

/// Создание задачи: из текста — карточка, в Redmine ничего до «Подтвердить»; проект — по названию или по родителю.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_issue_card_then_confirm() {
    let (f, base) = FakeRedmine::start(true).await;
    let e = env(&base, json!({}));
    let d = e.desk.clone();
    let web = serve(&d).await;
    assert!(crate::board::mcp::handle(&d, &Caller { project: PID.into(), role: Role::Curator, chat: None }, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .await
        .unwrap()["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == TOOL_CREATE));
    // Нужен проект или родитель; неизвестные проект, трекер и приоритет называют, что есть.
    assert!(tool(&e, Role::Curator, TOOL_CREATE, json!({ "subject": "Кнопка" })).await.unwrap_err().to_string().contains("Нужен проект"));
    assert!(tool(&e, Role::Curator, TOOL_CREATE, json!({ "subject": "Кнопка", "project": "Нет" })).await.unwrap_err().to_string().contains("«Мобайл»"));
    assert!(tool(&e, Role::Curator, TOOL_CREATE, json!({ "subject": "Кнопка", "project": "acme", "tracker": "Эпик" })).await.unwrap_err().to_string().contains("«Фича»"));
    assert!(tool(&e, Role::Curator, TOOL_CREATE, json!({ "subject": " ", "project": "acme" })).await.is_err());
    let r = tool(&e, Role::Curator, TOOL_CREATE, json!({ "subject": "Кнопка оплаты", "description": "Сделать", "project": "мобайл", "tracker": "фича", "priority": "Высокий" })).await.unwrap();
    assert_eq!(r["posted"], false);
    assert!(f.0.lock().unwrap().new_issues.is_empty(), "текст сам не создаёт");
    let card = d.approvals.pending().into_iter().find(|a| a.kind == ApprovalKind::Redmine).expect("карточка");
    assert_eq!(card.summary, "Создать задачу в «Мобайл»: «Кнопка оплаты», трекер Фича, приоритет Высокий");
    let (code, draft) = get_json(&web, &format!("/api/redmine/drafts/{}", card.id)).await;
    assert_eq!((code, draft["action"]["kind"].as_str()), (200, Some("create")));
    // «Подтвердить» — задача создана, второе нажатие ничего не делает.
    let (code, v) = post(&web, &format!("/api/approvals/{}/decide", card.id), json!({ "decision": "allow" })).await;
    assert_eq!((code, v["state"].as_str()), (200, Some("allowed")), "{v}");
    {
        let s = f.0.lock().unwrap();
        assert_eq!(s.new_issues.len(), 1);
        let i = &s.new_issues[0]["issue"];
        assert_eq!((i["project_id"].as_i64(), i["tracker_id"].as_i64(), i["priority_id"].as_i64()), (Some(2), Some(2), Some(4)));
        assert_eq!((i["subject"].as_str(), i["description"].as_str()), (Some("Кнопка оплаты"), Some("Сделать")));
    }
    post(&web, &format!("/api/approvals/{}/decide", card.id), json!({ "decision": "allow" })).await;
    assert_eq!(f.0.lock().unwrap().new_issues.len(), 1);
    // Подзадача: проект берётся у родителя; «Отмена» — ничего.
    tool(&e, Role::Chat, TOOL_CREATE, json!({ "subject": "Подзадача", "parent": ID })).await.unwrap();
    let card = d.approvals.pending().into_iter().find(|a| a.kind == ApprovalKind::Redmine).unwrap();
    assert!(card.summary.contains("«Acme»") && card.summary.contains(&format!("подзадача #{ID}")), "{}", card.summary);
    post(&web, &format!("/api/approvals/{}/decide", card.id), json!({ "decision": "deny" })).await;
    assert_eq!(f.0.lock().unwrap().new_issues.len(), 1);
    // «Изменить»: диалог создаёт сам с поправленной темой и закрывает карточку.
    tool(&e, Role::Curator, TOOL_CREATE, json!({ "subject": "Черновик", "project": "acme" })).await.unwrap();
    let card = d.approvals.pending().into_iter().find(|a| a.kind == ApprovalKind::Redmine).unwrap();
    let (code, v) = post(&web, &format!("/api/p/{PID}/redmine/issues"), json!({ "projectId": 1, "subject": "Исправлено", "description": "", "draft": card.id })).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["id"], 5002);
    assert!(d.approvals.pending().iter().all(|a| a.kind != ApprovalKind::Redmine));
    assert_eq!(f.0.lock().unwrap().new_issues.last().unwrap()["issue"]["subject"], "Исправлено");
}
