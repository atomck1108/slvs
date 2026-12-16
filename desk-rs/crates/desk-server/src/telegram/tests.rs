//! Telegram против поддельного Bot API (локальный axum): привязка, чужие, карточки и кнопки,
//! опасное одним нажатием, решение в панели, текстовый ответ, 429, токен нигде не виден; карточка
//! новой версии: одна на версию, «Обновить» без второго процесса, итог, «Позже», `/update`.

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::approvals::{Approval, ApprovalState, Decision};
use crate::board::memory::{Agent, Step};
use crate::board::tests::{env_board, Env};
use crate::claude_api::{ApprovalRequest, PermissionAnswer};

const TOKEN: &str = "123456789:AAHfiqksKZ8WmR2zSjiQ7_v4TMAKdiHm9T0";
const OWNER: i64 = 4242;
const STRANGER: i64 = 777;

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<(String, Value)>>,
    updates: Mutex<Vec<Value>>,
    next_update: AtomicI64,
    next_msg: AtomicI64,
    /// Сколько раз ответить 429 на `sendMessage`.
    busy: AtomicU64,
}

impl Fake {
    fn push(&self, mut u: Value) {
        u["update_id"] = json!(self.next_update.fetch_add(1, Ordering::SeqCst) + 1);
        self.updates.lock().unwrap().push(u);
    }
    fn calls(&self, method: &str) -> Vec<Value> {
        self.calls.lock().unwrap().iter().filter(|(m, _)| m == method).map(|(_, b)| b.clone()).collect()
    }
    /// Сообщение от `from`; возвращает его `message_id`.
    fn message(&self, from: i64, text: &str, reply_to: Option<i64>) -> i64 {
        self.message_with(from, json!({ "text": text }), reply_to)
    }
    /// Сообщение с полями `extra` (`text`, `caption`, `photo`, `document`).
    fn message_with(&self, from: i64, extra: Value, reply_to: Option<i64>) -> i64 {
        let id = 9000 + self.next_update.load(Ordering::SeqCst);
        let mut m = json!({ "message_id": id, "from": { "id": from, "first_name": "Т", "username": "owner" }, "chat": { "id": from, "type": "private" } });
        for (k, v) in extra.as_object().unwrap() {
            m[k] = v.clone();
        }
        if let Some(r) = reply_to {
            m["reply_to_message"] = json!({ "message_id": r });
        }
        self.push(json!({ "message": m }));
        id
    }
    fn tap(&self, from: i64, data: &str) {
        self.push(json!({ "callback_query": { "id": format!("cb{}", self.next_update.load(Ordering::SeqCst)), "from": { "id": from }, "message": { "message_id": 1, "chat": { "id": from } }, "data": data } }));
    }
}

/// Тело multipart (`sendPhoto` / `sendDocument`) → объект: поле → текст, файл → `{ file, size }`.
fn multipart(ct: &str, body: &[u8]) -> Value {
    let boundary = ct.split("boundary=").nth(1).unwrap_or("").trim_matches('"');
    let text = String::from_utf8_lossy(body);
    let mut out = serde_json::Map::new();
    for part in text.split(&format!("--{boundary}")) {
        let Some((head, value)) = part.split_once("\r\n\r\n") else { continue };
        let value = value.strip_suffix("\r\n").unwrap_or(value);
        let attr = |k: &str| head.split(&format!("{k}=\"")).nth(1).and_then(|r| r.split('"').next()).map(String::from);
        let Some(name) = attr("name") else { continue };
        let v = match attr("filename") {
            Some(file) => json!({ "file": file, "size": value.len() }),
            None => serde_json::from_str::<Value>(value).ok().filter(Value::is_object).unwrap_or_else(|| json!(value)),
        };
        out.insert(name, v);
    }
    Value::Object(out)
}

async fn bot_file(Path((bot, _path)): Path<(String, String)>) -> (axum::http::StatusCode, Vec<u8>) {
    if bot != format!("bot{TOKEN}") {
        return (axum::http::StatusCode::NOT_FOUND, vec![]);
    }
    (axum::http::StatusCode::OK, b"PHOTO-BYTES".to_vec())
}

async fn bot_api(State(f): State<Arc<Fake>>, Path((bot, method)): Path<(String, String)>, headers: HeaderMap, raw: Bytes) -> (axum::http::StatusCode, Json<Value>) {
    use axum::http::StatusCode;
    let ct = headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("");
    let body: Value = if ct.starts_with("multipart/") { multipart(ct, &raw) } else { serde_json::from_slice(&raw).unwrap_or(Value::Null) };
    if bot != format!("bot{TOKEN}") {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "ok": false, "error_code": 401, "description": "Unauthorized" })));
    }
    if method == "getUpdates" {
        let offset = body["offset"].as_i64().unwrap_or(0);
        for _ in 0..5 {
            let ups: Vec<Value> = f.updates.lock().unwrap().iter().filter(|u| u["update_id"].as_i64().unwrap() >= offset).cloned().collect();
            if !ups.is_empty() {
                return (StatusCode::OK, Json(json!({ "ok": true, "result": ups })));
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        return (StatusCode::OK, Json(json!({ "ok": true, "result": [] })));
    }
    if method == "sendMessage" && f.busy.load(Ordering::SeqCst) > 0 {
        f.busy.fetch_sub(1, Ordering::SeqCst);
        f.calls.lock().unwrap().push(("429".into(), body));
        return (StatusCode::TOO_MANY_REQUESTS, Json(json!({ "ok": false, "error_code": 429, "description": "Too Many Requests: retry after 1", "parameters": { "retry_after": 1 } })));
    }
    f.calls.lock().unwrap().push((method.clone(), body.clone()));
    let result = match method.as_str() {
        "getMe" => json!({ "id": 123456789, "is_bot": true, "username": "slvs_test_bot" }),
        "sendMessage" | "sendPhoto" | "sendDocument" => json!({ "message_id": f.next_msg.fetch_add(1, Ordering::SeqCst) + 100 }),
        "getFile" => json!({ "file_id": body["file_id"], "file_size": 11, "file_path": "photos/file_1.jpg" }),
        _ => json!(true),
    };
    (StatusCode::OK, Json(json!({ "ok": true, "result": result })))
}

struct T {
    e: Env,
    fake: Arc<Fake>,
    /// Адрес поддельного Bot API.
    base: String,
    logs: Arc<Mutex<Vec<u8>>>,
    _log_guard: tracing::subscriber::DefaultGuard,
}

#[derive(Clone)]
struct LogBuf(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for LogBuf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Настройки без задержки карточек (тесты ждут их сразу).
fn instant() -> super::Settings {
    super::Settings { delay_min: 0, ..Default::default() }
}

async fn start(paired: bool) -> T {
    // Журнал этого потока (тесты — на одном потоке tokio): проверка, что токен в него не попал.
    let logs = Arc::new(Mutex::new(Vec::new()));
    let buf = LogBuf(logs.clone());
    let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::DEBUG).with_ansi(false).with_writer(move || buf.clone()).finish();
    let guard = tracing::subscriber::set_default(sub);
    let e = env_board("merge", 1, json!({}), json!({}), json!({}));
    let fake = Arc::new(Fake::default());
    let app = Router::new().route("/{bot}/{method}", post(bot_api)).route("/file/{bot}/{*path}", get(bot_file)).with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let tg = e.desk.telegram.clone();
    tg.set_api(&format!("http://{addr}"), 1, Duration::from_millis(150));
    super::spawn(&e.desk);
    tg.set_token(TOKEN).unwrap();
    tg.set_settings(instant());
    let t = T { e, fake, base: format!("http://{addr}"), logs, _log_guard: guard };
    if paired {
        let code = tg.start_pairing().unwrap();
        t.fake.message(OWNER, &format!("/start {code}"), None);
        wait(|| tg.status_json()["paired"].is_object(), "привязка").await;
        // Ответ «привязана» уходит после записи привязки: дождаться, чтобы он не забрал 429 теста.
        wait(|| card_text(&t, "S.L.V.S. привязана"), "ответ о привязке").await;
    }
    t
}

async fn wait(ok: impl Fn() -> bool, what: &str) {
    for _ in 0..150 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    panic!("не дождались: {what}");
}

fn req(id: &str, cmd: &str, dangerous: bool) -> ApprovalRequest {
    ApprovalRequest {
        request_id: id.into(),
        session_id: "s1".into(),
        project_id: "mega".into(),
        task_key: Some("board:t1".into()),
        session_title: "#12 Сборка".into(),
        tool_name: "Bash".into(),
        what: format!("Bash: {cmd}"),
        url: "#/p/mega/t/board%3At1".into(),
        tag: "perm:s1".into(),
        model: None,
        dangerous,
        detail: cmd.into(),
        ..Default::default()
    }
}

/// Кнопка последнего сообщения или правки с этой подписью → её `callback_data`.
fn button(t: &T, label: &str) -> String {
    let all: Vec<Value> = t.fake.calls.lock().unwrap().iter().filter(|(m, _)| m == "sendMessage" || m == "editMessageText").map(|(_, b)| b.clone()).collect();
    for b in all.iter().rev() {
        for row in b["reply_markup"]["inline_keyboard"].as_array().into_iter().flatten() {
            for btn in row.as_array().unwrap() {
                if btn["text"].as_str().is_some_and(|x| x.starts_with(label)) {
                    return btn["callback_data"].as_str().unwrap().to_string();
                }
            }
        }
    }
    panic!("нет кнопки «{label}»: {all:#?}");
}

fn add(t: &T, r: ApprovalRequest) -> Approval {
    t.e.desk.approvals.add(Approval::from_request(&r, "Mega".into())).unwrap()
}

fn card_text(t: &T, needle: &str) -> bool {
    t.fake.calls("sendMessage").iter().any(|b| b["text"].as_str().unwrap_or("").contains(needle) && b["chat_id"] == OWNER)
}

fn edited(t: &T, needle: &str) -> Option<Value> {
    t.fake.calls("editMessageText").into_iter().rev().find(|b| b["text"].as_str().unwrap_or("").contains(needle))
}

#[tokio::test]
async fn pairing_with_code_and_strangers_ignored() {
    let t = start(false).await;
    let tg = t.e.desk.telegram.clone();
    // Без кода привязки и с чужим кодом — ничего.
    t.fake.message(STRANGER, "/start AAAA", None);
    let code = tg.start_pairing().unwrap();
    t.fake.message(STRANGER, "/start WRONG", None);
    wait(|| tg.status_json()["ignored"].as_u64() == Some(2), "чужие пропущены").await;
    assert!(tg.status_json()["paired"].is_null());
    let st = tg.status_json();
    assert_eq!(st["pairing"]["command"], format!("/start {code}"));
    assert_eq!(st["pairing"]["link"], format!("https://t.me/slvs_test_bot?start={code}"));
    t.fake.message(OWNER, &format!("/start {code}"), None);
    wait(|| tg.status_json()["paired"].is_object(), "привязка").await;
    assert_eq!(tg.status_json()["paired"]["name"], "@owner");
    assert!(tg.status_json()["pairing"].is_null(), "код одноразовый");
    // Тот же код второй раз (другой человек) — не перепривязывает.
    t.fake.message(STRANGER, &format!("/start {code}"), None);
    // Карточка — владельцу; чужое нажатие на её кнопку ничего не решает.
    let a = add(&t, req("r1", "make lint", false));
    wait(|| card_text(&t, "make lint"), "карточка").await;
    t.fake.tap(STRANGER, &button(&t, "Разрешить"));
    t.fake.message(STRANGER, "привет", None);
    wait(|| tg.status_json()["ignored"].as_u64() == Some(5), "чужие пропущены").await;
    assert_eq!(t.e.desk.approvals.get(&a.id).unwrap().state, ApprovalState::Pending);
    assert!(t.e.fake.answers.lock().unwrap().is_empty());
    assert!(t.fake.calls("sendMessage").iter().all(|b| b["chat_id"] == OWNER), "чужим ничего не пишем");
    // Отвязать — карточки больше не приходят.
    tg.unpair();
    add(&t, req("r2", "make docs", false));
    tg.reconcile(&t.e.desk).await;
    assert!(!card_text(&t, "make docs"));
}

#[tokio::test]
async fn permission_card_tap_resolves_with_by_telegram() {
    let t = start(true).await;
    let a = add(&t, req("r1", "cargo test -p desk-server && git push origin feature", false));
    wait(|| card_text(&t, "cargo test -p desk-server"), "карточка").await;
    let msg = t.fake.calls("sendMessage").into_iter().find(|b| b["text"].as_str().unwrap().contains("cargo test")).unwrap();
    let text = msg["text"].as_str().unwrap();
    assert!(text.contains("Mega") && text.contains("#12 Сборка") && text.contains("Почему спрашивают вас:"), "{text}");
    // Команда — блоком кода, разметка HTML.
    assert_eq!(msg["parse_mode"], "HTML");
    assert!(text.contains("<pre><code class=\"language-bash\">cargo test -p desk-server &amp;&amp; git push origin feature</code></pre>"), "{text}");
    let data = button(&t, "Разрешить");
    assert!(data.len() <= 64 && !data.contains("r1"), "в callback_data — токен, не id: {data}");
    t.fake.tap(OWNER, &data);
    wait(|| t.e.desk.approvals.get(&a.id).unwrap().state == ApprovalState::Allowed, "решено").await;
    let a = t.e.desk.approvals.get(&a.id).unwrap();
    assert_eq!(a.by.as_deref(), Some("telegram"));
    let answers = t.e.fake.answers.lock().unwrap().clone();
    assert!(matches!(answers.as_slice(), [(s, r, PermissionAnswer::Allow { .. })] if s == "s1" && r == "r1"), "{answers:?}");
    wait(|| edited(&t, "✓ Разрешено (в Telegram)").is_some(), "сообщение поправлено").await;
    assert_eq!(edited(&t, "✓ Разрешено").unwrap()["reply_markup"]["inline_keyboard"], json!([]));
    assert!(!t.fake.calls("answerCallbackQuery").is_empty());
    // Старый токен после закрытия карточки — «уже закрыта», второго ответа CLI нет.
    t.fake.tap(OWNER, &data);
    wait(|| t.fake.calls("answerCallbackQuery").iter().any(|b| b["text"] == "Карточка уже закрыта"), "устаревшая кнопка").await;
    assert_eq!(t.e.fake.answers.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn danger_allowed_with_one_tap() {
    let t = start(true).await;
    let a = add(&t, req("d1", "git push --force origin main", true));
    wait(|| card_text(&t, "🔴 Опасное действие"), "опасная карточка").await;
    assert!(card_text(&t, "опасное действие — решает только владелец"));
    t.fake.tap(OWNER, &button(&t, "Разрешить"));
    wait(|| t.e.desk.approvals.get(&a.id).unwrap().state == ApprovalState::Allowed, "разрешено одним нажатием").await;
    assert_eq!(t.e.desk.approvals.get(&a.id).unwrap().by.as_deref(), Some("telegram"));
    assert!(edited(&t, "Точно").is_none(), "без второго вопроса");
    // Режим «только в панели»: кнопки «Разрешить» нет вовсе.
    let tg = t.e.desk.telegram.clone();
    tg.set_settings(super::Settings { danger: super::DangerMode::Off, ..instant() });
    add(&t, req("d2", "sudo rm -rf /opt/x", true));
    wait(|| card_text(&t, "sudo rm"), "вторая опасная").await;
    let msg = t.fake.calls("sendMessage").into_iter().find(|b| b["text"].as_str().unwrap().contains("sudo rm")).unwrap();
    assert_eq!(msg["reply_markup"]["inline_keyboard"][0].as_array().unwrap().len(), 1, "{msg}");
    assert_eq!(msg["reply_markup"]["inline_keyboard"][0][0]["text"], "Отклонить");
}

#[tokio::test]
async fn resolved_elsewhere_edits_message() {
    let t = start(true).await;
    let a = add(&t, req("r1", "make lint", false));
    wait(|| card_text(&t, "make lint"), "карточка").await;
    // Ответ в панели (тот же путь, что `POST /api/approvals/:id/decide`).
    let r = crate::approvals::decide_as(&t.e.desk, &a.id, Decision::Deny, "ui".into()).await;
    assert!(r.status().is_success());
    wait(|| edited(&t, "✗ Отклонено (в панели)").is_some(), "правка после панели").await;
    // Выключенный вид не приходит.
    let tg = t.e.desk.telegram.clone();
    let mut s = instant();
    s.kinds.insert("tool".into(), false);
    tg.set_settings(s);
    add(&t, req("r2", "make docs", false));
    tg.reconcile(&t.e.desk).await;
    assert!(!card_text(&t, "make docs"));
}

#[tokio::test]
async fn free_text_reply_answers_decisions_question() {
    let t = start(true).await;
    let d = t.e.desk.clone();
    // «Нужны решения» по умолчанию выключены — включить.
    let mut s = instant();
    s.kinds.insert("digest".into(), true);
    d.telegram.set_settings(s);
    d.board.memory.update("mega", &Agent::Curator, |m| {
        m.plan.steps.push(Step { id: 1, text: "Выбрать домен".into(), status: "waiting".into(), waiting_for: Some("owner".into()), question: Some("Какой домен?".into()), ..Default::default() });
        m.plan.next_id = 2;
    });
    crate::board::decisions::sync_plan(&d, "mega");
    let card = crate::board::decisions::flush(&d, "mega", None).await.expect("карточка");
    wait(|| card_text(&t, "Какой домен?"), "сообщение «Нужны решения»").await;
    let msg = t.fake.calls("sendMessage").into_iter().find(|b| b["text"].as_str().unwrap().contains("Какой домен?")).unwrap();
    assert_eq!(t.fake.calls("sendMessage").iter().filter(|b| b["text"].as_str().unwrap().contains("Нужны решения")).count(), 1, "одна пачка — одно сообщение");
    let mid = t.fake.calls("sendMessage").iter().position(|b| b == &msg).unwrap() as i64 + 100;
    t.fake.message(OWNER, "example.org", Some(mid));
    wait(|| d.approvals.get(&card.id).unwrap().state == ApprovalState::Answered, "вопрос отвечен").await;
    assert_eq!(d.approvals.get(&card.id).unwrap().by.as_deref(), Some("telegram"));
    let step = d.board.memory.get("mega", &Agent::Curator).plan.steps[0].clone();
    assert_eq!(step.answer.as_deref(), Some("example.org"), "ответ — в пункт плана");
    wait(|| edited(&t, "✓ Отвечено (в Telegram)").is_some(), "сообщение закрыто").await;
    assert!(card_text(&t, "Ответ передан"));
}

/// Вопрос агента: все вопросы и варианты в сообщении; вариант — кнопкой, свой ответ — текстом;
/// ответы уходят в сессию одним ответом, когда отвечены все вопросы.
#[tokio::test]
async fn agent_question_answered_with_buttons_and_text() {
    let t = start(true).await;
    let input = json!({ "questions": [
        { "header": "Хранилище", "question": "Где хранить историю?", "multiSelect": false,
          "options": [ { "label": "telegram.json", "description": "рядом с токеном" }, { "label": "Отдельный файл", "description": "jsonl с обрезкой" } ] },
        { "question": "Звук в тихие часы?", "options": [ { "label": "Со звуком" }, { "label": "Без звука" } ] } ] });
    let r = ApprovalRequest { tool_name: "AskUserQuestion".into(), what: "вопрос: Где хранить историю?".into(), detail: input.to_string(), input, ..req("q1", "", false) };
    let a = add(&t, r);
    wait(|| card_text(&t, "Звук в тихие часы?"), "карточка вопроса").await;
    assert!(card_text(&t, "[Хранилище] Где хранить историю?") && card_text(&t, "• Отдельный файл — jsonl с обрезкой"), "все вопросы и варианты с описаниями");
    t.fake.tap(OWNER, &button(&t, "1: Отдельный файл"));
    wait(|| edited(&t, "✓ Отдельный файл").is_some(), "выбор отмечен").await;
    assert!(t.e.fake.answers.lock().unwrap().is_empty(), "второй вопрос ещё без ответа");
    t.fake.tap(OWNER, &button(&t, "2: ✍ Свой ответ"));
    wait(|| card_text(&t, "Свой ответ на «Звук в тихие часы?»"), "просьба о своём ответе").await;
    let calls = t.fake.calls("sendMessage");
    let prompt = calls.iter().position(|b| b["text"].as_str().unwrap().starts_with("Свой ответ на")).unwrap() as i64 + 100;
    t.fake.message(OWNER, "Только днём", Some(prompt));
    wait(|| t.e.desk.approvals.get(&a.id).unwrap().state == ApprovalState::Answered, "вопрос отвечен").await;
    assert_eq!(t.e.desk.approvals.get(&a.id).unwrap().by.as_deref(), Some("telegram"));
    let answers = t.e.fake.answers.lock().unwrap().clone();
    let want: std::collections::BTreeMap<String, String> = [("Где хранить историю?".to_string(), "Отдельный файл".to_string()), ("Звук в тихие часы?".to_string(), "Только днём".to_string())].into();
    assert!(matches!(answers.as_slice(), [(s, r, PermissionAnswer::Allow { answers: Some(m), .. })] if s == "s1" && r == "q1" && *m == want), "{answers:?}");
    wait(|| edited(&t, "✓ Отвечено (в Telegram)").is_some(), "сообщение закрыто").await;
}

#[tokio::test]
async fn rate_limit_429_retries_once_and_sends_once() {
    let t = start(true).await;
    t.fake.busy.store(1, Ordering::SeqCst);
    let started = std::time::Instant::now();
    add(&t, req("r1", "make lint", false));
    wait(|| card_text(&t, "make lint"), "карточка после 429").await;
    assert!(started.elapsed() >= Duration::from_millis(900), "ждали retry_after");
    assert_eq!(t.fake.calls("429").len(), 1);
    assert_eq!(t.fake.calls("sendMessage").iter().filter(|b| b["text"].as_str().unwrap().contains("make lint")).count(), 1, "не продублировано");
}

#[tokio::test]
async fn token_never_in_logs_responses_or_messages() {
    let t = start(true).await;
    let tg = t.e.desk.telegram.clone();
    // Команда с токеном бота и ключом: в сообщении — маска.
    add(&t, req("r1", &format!("curl https://api.telegram.org/bot{TOKEN}/getMe -H 'X-Api-Key: sk-abcdef1234567890XYZ'"), false));
    wait(|| card_text(&t, "curl"), "карточка").await;
    // Ошибка с токеном в адресе (сервер недоступен) — в статусе и журнале без токена.
    tg.set_api("http://127.0.0.1:9", 1, Duration::from_millis(150));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let _ = tg.test().await;
    let status = tg.status_json().to_string();
    assert!(status.contains("tokenSet") && !status.contains(TOKEN) && !status.contains("AAHfiq"), "{status}");
    assert!(tg.status_json()["lastError"].is_string(), "ошибка записана");
    let file = std::fs::read_to_string(t.e.desk.paths.data_dir.join(super::FILE)).unwrap();
    assert!(file.contains(TOKEN), "токен хранится в файле");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(t.e.desk.paths.data_dir.join(super::FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    for (_, b) in t.fake.calls.lock().unwrap().iter() {
        let s = b.to_string();
        assert!(!s.contains("AAHfiq") && !s.contains("sk-abcdef"), "{s}");
    }
    let logs = String::from_utf8_lossy(&t.logs.lock().unwrap()).to_string();
    assert!(logs.contains("telegram"), "журнал пишется: {logs}");
    assert!(!logs.contains("AAHfiq"), "{logs}");
    // Убрать токен — опрос останавливается, статус «не задан».
    tg.set_token("").unwrap();
    assert_eq!(tg.status_json()["tokenSet"], false);
    assert!(tg.set_token("не токен").is_err());
}

// ---------- новая версия панели ----------

/// Клон-«установка» с этим скриптом сборки; `install.json` — в данные панели теста.
fn install(t: &T, script: &str) -> crate::update::tests::Repos {
    let r = crate::update::tests::repos(script);
    let data = &t.e.desk.paths.data_dir;
    std::fs::copy(r.data.join(crate::update::INSTALL_FILE), data.join(crate::update::INSTALL_FILE)).unwrap();
    r
}

async fn wait_long(ok: impl Fn() -> bool, what: &str) {
    for _ in 0..500 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    panic!("не дождались: {what}");
}

fn sent_count(t: &T, needle: &str) -> usize {
    t.fake.calls("sendMessage").iter().filter(|b| b["text"].as_str().unwrap_or("").contains(needle)).count()
}

fn answered(t: &T, text: &str) -> bool {
    t.fake.calls("answerCallbackQuery").iter().any(|b| b["text"] == text)
}

fn runs(r: &crate::update::tests::Repos) -> usize {
    std::fs::read_to_string(r.clone.parent().unwrap().join("runs.txt")).map(|s| s.lines().count()).unwrap_or(0)
}

async fn new_version(t: &T) {
    t.e.desk.updater.check().await;
    t.e.desk.bus.emit(crate::types::DeskEvent::UpdateChanged { manual: false });
    wait_long(|| card_text(t, "Новая версия S.L.V.S."), "карточка новой версии").await;
}

/// Найдена новая версия → одна карточка (версии, коммиты, «Обновить» / «Позже»); чужое нажатие
/// ничего не запускает; «Обновить» — тот же `Updater::apply`: карточка «запущено», повторное нажатие
/// и кнопка панели — «уже идёт», скрипт запущен один раз; итог переживает перезапуск
/// (`telegram.json`) и приходит «обновлено до …».
#[tokio::test]
async fn update_card_once_per_version_and_single_install() {
    let t = start(true).await;
    let d = t.e.desk.clone();
    let tg = d.telegram.clone();
    let r = install(&t, "echo run >> ../runs.txt\nsleep 4\nexit 0\n");
    let latest = crate::update::tests::push_new(&r, 12);
    new_version(&t).await;
    let card = t.fake.calls("sendMessage").into_iter().find(|b| b["text"].as_str().unwrap().contains("Новая версия")).unwrap();
    let text = card["text"].as_str().unwrap();
    assert_eq!(card["parse_mode"], "HTML");
    assert!(text.contains(&format!("Установлена: {} → новая: {}", &r.installed[..7], &latest[..7])), "{text}");
    assert!(text.contains("Новое в origin (12):") && text.contains("изменение 11") && text.contains("…и ещё 4"), "коротко, с лимитом: {text}");
    let rows = card["reply_markup"]["inline_keyboard"][0].as_array().unwrap();
    assert_eq!(rows.iter().map(|b| b["text"].as_str().unwrap()).collect::<Vec<_>>(), ["⬆️ Обновить", "Позже"]);
    // Повторные проверки и сверки той же версии — без второй карточки.
    for _ in 0..3 {
        d.updater.check().await;
        tg.reconcile_update(&d, false).await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(sent_count(&t, "Новая версия"), 1);
    // Чужой не запускает.
    let data = button(&t, "⬆️ Обновить");
    t.fake.tap(STRANGER, &data);
    wait(|| tg.status_json()["ignored"].as_u64() == Some(1), "чужое нажатие пропущено").await;
    assert_eq!(d.updater.status().await.state, "idle");
    // Владелец: запущено.
    t.fake.tap(OWNER, &data);
    wait_long(|| edited(&t, "Обновление запущено (из Telegram)").is_some(), "карточка «запущено»").await;
    assert_eq!(edited(&t, "Обновление запущено").unwrap()["reply_markup"]["inline_keyboard"], json!([]));
    wait(|| answered(&t, "Обновление запущено"), "ответ на нажатие").await;
    // Повторное нажатие и кнопка панели, пока идёт, — «уже идёт».
    t.fake.tap(OWNER, &data);
    wait_long(|| answered(&t, crate::update::ALREADY), "повтор — «уже идёт»").await;
    assert_eq!(crate::update::start(&d).await.unwrap_err(), crate::update::ALREADY);
    // Bot API недоступен («перезапуск»): ход обновления — в telegram.json, итог не потерян.
    let fake_api = tg.base.lock().unwrap().clone();
    tg.set_api("http://127.0.0.1:9", 1, Duration::from_millis(150));
    let file = d.paths.data_dir.join(super::FILE);
    let stored: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(stored["update"]["state"], "applying", "{stored}");
    for _ in 0..500 {
        if d.updater.status().await.state == "idle" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    tg.set_api(&fake_api, 1, Duration::from_millis(150));
    wait_long(|| card_text(&t, &format!("✅ Панель обновлена до {}", &latest[..7])), "«обновлено до»").await;
    wait(|| edited(&t, &format!("✓ Обновлено до {}", &latest[..7])).is_some(), "карточка закрыта").await;
    assert_eq!(runs(&r), 1, "скрипт установки запущен один раз");
    assert_eq!(sent_count(&t, "Панель обновлена"), 1);
}

/// Сбой сборки — сообщение с ошибкой и хвостом журнала, в карточке «Повторить».
#[tokio::test]
async fn failed_update_reports_log_tail() {
    let t = start(true).await;
    let r = install(&t, "echo 'шаг 1'\necho 'yarn: команда не найдена' >&2\nexit 3\n");
    crate::update::tests::push_new(&r, 1);
    new_version(&t).await;
    t.fake.tap(OWNER, &button(&t, "⬆️ Обновить"));
    wait_long(|| card_text(&t, "Обновление S.L.V.S. не удалось"), "сообщение об ошибке").await;
    let msg = t.fake.calls("sendMessage").into_iter().find(|b| b["text"].as_str().unwrap().contains("не удалось")).unwrap();
    let text = msg["text"].as_str().unwrap();
    assert!(text.contains("кодом 3") && text.contains("<pre>") && text.contains("yarn: команда не найдена"), "{text}");
    wait(|| edited(&t, "Прошлое обновление не удалось").is_some(), "карточка с «Повторить»").await;
    button(&t, "🔄 Повторить");
}

/// `/update`: без установки — объяснение, без новой версии — «последняя», с новой — карточка
/// (и вручную заново); «Позже» — без повторов на эту версию; чужой `/update` пропущен.
#[tokio::test]
async fn update_command_and_later() {
    let t = start(true).await;
    let tg = t.e.desk.telegram.clone();
    t.fake.message(OWNER, "/update", None);
    wait(|| card_text(&t, "недоступно для этой установки"), "без установки").await;
    let r = install(&t, "exit 0\n");
    t.fake.message(OWNER, "/update", None);
    wait_long(|| card_text(&t, &format!("Установлена последняя версия: {}", &r.installed[..7])), "последняя версия").await;
    t.fake.message(STRANGER, "/update", None);
    wait(|| tg.status_json()["ignored"].as_u64() == Some(1), "чужой /update").await;
    crate::update::tests::push_new(&r, 2);
    t.fake.message(OWNER, "/update", None);
    wait_long(|| card_text(&t, "Новая версия S.L.V.S."), "карточка по /update").await;
    t.fake.tap(OWNER, &button(&t, "Позже"));
    wait(|| edited(&t, "Отложено").is_some(), "отложено").await;
    tg.reconcile_update(&t.e.desk, false).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(sent_count(&t, "Новая версия"), 1, "после «Позже» эта версия не повторяется");
    t.fake.message(OWNER, "/update", None);
    wait_long(|| sent_count(&t, "Новая версия") == 2, "вручную — снова").await;
}

#[test]
fn quiet_hours() {
    let mut s = instant();
    assert!(!s.quiet_at(3 * 60));
    s.quiet = Some(super::Quiet { from: "23:00".into(), to: "08:00".into() });
    assert!(s.quiet_at(23 * 60 + 30) && s.quiet_at(3 * 60) && !s.quiet_at(8 * 60) && !s.quiet_at(12 * 60));
    s.quiet = Some(super::Quiet { from: "13:00".into(), to: "14:00".into() });
    assert!(s.quiet_at(13 * 60 + 5) && !s.quiet_at(14 * 60));
    assert!(s.kind_on(crate::approvals::ApprovalKind::Budget));
}

// ---------- кураторы пишут сами ----------

fn curator() -> crate::board::Caller {
    crate::board::Caller { project: "mega".into(), role: crate::board::Role::Curator, chat: None }
}

async fn send_telegram(t: &T, args: Value) -> anyhow::Result<Value> {
    crate::board::mcp::call(&t.e.desk, &curator(), "send_telegram", &args).await
}

/// Последнее, что ушло куратору проекта (поддельный бэкенд доски): (сессия, текст для модели).
fn to_curator(t: &T, needle: &str) -> Option<(String, String)> {
    t.e.fake.sent.lock().unwrap().iter().rev().find(|(_, p)| p.contains(needle)).cloned()
}

#[tokio::test]
async fn send_telegram_needs_paired_bot_and_is_curator_only() {
    let t = start(false).await;
    let e = send_telegram(&t, json!({ "text": "итог" })).await.unwrap_err().to_string();
    assert!(e.contains("не привязан"), "{e}");
    assert!(t.fake.calls("sendMessage").is_empty());
    let names = |tools: Vec<Value>| tools.iter().filter_map(|x| x["name"].as_str().map(String::from)).collect::<Vec<_>>();
    assert!(names(crate::board::mcp::curator_tools()).contains(&"send_telegram".to_string()));
    assert!(!names(crate::board::mcp::task_tools()).contains(&"send_telegram".to_string()));
    assert!(!names(crate::board::mcp::chat_tools(&t.e.desk, "mega")).contains(&"send_telegram".to_string()));
    let ctx = crate::board::project_ctx(&t.e.desk.config(), "mega").unwrap();
    let prompt = crate::board::prompts::curator_prompt(&ctx, "", "");
    assert!(prompt.contains("send_telegram") && prompt.contains("[из Telegram]"), "промпт куратора описывает send_telegram");
    t.e.desk.telegram.set_token("").unwrap();
    let e = send_telegram(&t, json!({ "text": "итог" })).await.unwrap_err().to_string();
    assert!(e.contains("не настроен"), "{e}");
}

#[tokio::test]
async fn send_telegram_prefix_quiet_hours_files_and_long_text() {
    let t = start(true).await;
    let tg = &t.e.desk.telegram;
    // Тихие часы — сейчас: сообщения без звука.
    let now = chrono::Local::now();
    let hm = |d: chrono::DateTime<chrono::Local>| d.format("%H:%M").to_string();
    tg.set_settings(super::Settings { quiet: Some(super::Quiet { from: hm(now - chrono::Duration::hours(1)), to: hm(now + chrono::Duration::hours(1)) }), ..instant() });
    let r = send_telegram(&t, json!({ "text": "**Итог**: готово `make` ключ sk-live-1234567890abcdefgh" })).await.unwrap();
    let m = t.fake.calls("sendMessage").into_iter().find(|b| b["text"].as_str().unwrap_or("").contains("Куратор · Mega")).expect("сообщение куратора");
    assert_eq!(m["chat_id"], OWNER);
    assert_eq!(m["parse_mode"], "HTML");
    assert_eq!(m["disable_notification"], true);
    let text = m["text"].as_str().unwrap();
    assert!(text.contains("<b>Итог</b>") && text.contains("<code>make</code>") && !text.contains("sk-live"), "{text}");
    assert!(r["message_id"].as_i64().unwrap() >= 100, "{r}");

    // Картинка — sendPhoto с подписью, файл — sendDocument.
    std::fs::write(t.e.repo.join("shot.png"), b"\x89PNG\r\n\x1a\nxxxx").unwrap();
    std::fs::write(t.e.repo.join("build.log"), "error: x").unwrap();
    send_telegram(&t, json!({ "text": "скрин", "path": t.e.repo.join("shot.png") })).await.unwrap();
    let p = t.fake.calls("sendPhoto").pop().expect("sendPhoto");
    assert_eq!(p["chat_id"], OWNER.to_string());
    assert_eq!(p["photo"]["file"], "shot.png");
    assert!(p["caption"].as_str().unwrap().contains("Куратор · Mega") && p["caption"].as_str().unwrap().contains("скрин"), "{p}");
    assert_eq!(p["disable_notification"], "true");
    send_telegram(&t, json!({ "text": "журнал", "path": t.e.repo.join("build.log") })).await.unwrap();
    let d = t.fake.calls("sendDocument").pop().expect("sendDocument");
    assert_eq!(d["document"]["file"], "build.log");
    let e = send_telegram(&t, json!({ "text": "x", "path": "/etc/hostname" })).await.unwrap_err().to_string();
    assert!(e.contains("вне папок"), "{e}");

    // Длинный текст: до трёх частей, длиннее — начало и файл .md.
    let before = t.fake.calls("sendMessage").len();
    send_telegram(&t, json!({ "text": "строка текста отчёта\n".repeat(400) })).await.unwrap();
    let parts: Vec<Value> = t.fake.calls("sendMessage").split_off(before);
    assert!((2..=3).contains(&parts.len()), "{}", parts.len());
    assert!(parts.iter().all(|b| super::render::units(b["text"].as_str().unwrap()) <= super::render::LIMIT));
    let docs = t.fake.calls("sendDocument").len();
    let r = send_telegram(&t, json!({ "text": "строка текста отчёта\n".repeat(2000) })).await.unwrap();
    assert_eq!(r["message_ids"].as_array().unwrap().len(), 2, "{r}");
    let full = t.fake.calls("sendDocument").pop().unwrap();
    assert_eq!(t.fake.calls("sendDocument").len(), docs + 1);
    assert!(full["document"]["file"].as_str().unwrap().ends_with(".md"), "{full}");
    // Токен нигде.
    let logs = String::from_utf8_lossy(&t.logs.lock().unwrap()).to_string();
    assert!(!logs.contains(TOKEN));
}

#[tokio::test]
async fn owner_reply_reaches_curator_even_after_restart() {
    let t = start(true).await;
    let r = send_telegram(&t, json!({ "text": "Сделала, проверь" })).await.unwrap();
    let mid = r["message_id"].as_i64().unwrap();
    // Чужой реплай — мимо.
    let ignored = t.e.desk.telegram.status_json()["ignored"].as_u64().unwrap();
    t.fake.message(STRANGER, "чужое", Some(mid));
    wait(|| t.e.desk.telegram.status_json()["ignored"].as_u64().unwrap() > ignored, "чужой пропущен").await;
    // Реплай владельца — в чат куратора, с пометкой, отмечен реакцией.
    let own = t.fake.message(OWNER, "давай дальше", Some(mid));
    wait(|| to_curator(&t, "[из Telegram] давай дальше").is_some(), "реплай у куратора").await;
    wait(|| t.fake.calls("setMessageReaction").iter().any(|b| b["message_id"] == own), "реакция").await;
    assert!(to_curator(&t, "чужое").is_none());
    let (sid, _) = to_curator(&t, "давай дальше").unwrap();
    assert_eq!(t.e.desk.board.get("mega").curator.session_id.as_deref(), Some(sid.as_str()));

    // Фото реплаем: скачано во вложения проекта и приложено.
    t.fake.message_with(OWNER, json!({ "caption": "вот скрин", "photo": [{ "file_id": "small" }, { "file_id": "big" }] }), Some(mid));
    wait(|| to_curator(&t, "[из Telegram] вот скрин").is_some(), "фото у куратора").await;
    let (_, prompt) = to_curator(&t, "вот скрин").unwrap();
    assert!(prompt.contains("[Вложение: tg-"), "{prompt}");
    let file = crate::uploads::ATTACH_LINE_RE.captures(&prompt).map(|c| c[2].to_string()).unwrap();
    assert!(file.contains("/uploads/mega/"), "{file}");
    assert_eq!(std::fs::read(&file).unwrap(), b"PHOTO-BYTES");
    assert_eq!(t.fake.calls("getFile").pop().unwrap()["file_id"], "big");

    // Перезапуск панели: сопоставление — с диска.
    let tg2 = super::Telegram::load(&t.e.desk.paths.data_dir, &*t.e.desk.env);
    tg2.set_api(&t.base, 1, Duration::from_secs(60));
    let (bot, _) = tg2.ready().expect("привязка с диска");
    let u = json!({ "message": { "message_id": 9999, "from": { "id": OWNER }, "chat": { "id": OWNER, "type": "private" }, "text": "после перезапуска", "reply_to_message": { "message_id": mid } } });
    tg2.handle_update(&t.e.desk, &bot, &u).await;
    assert!(to_curator(&t, "[из Telegram] после перезапуска").is_some());
    let u = json!({ "message": { "message_id": 9998, "from": { "id": STRANGER }, "chat": { "id": STRANGER, "type": "private" }, "text": "взлом", "reply_to_message": { "message_id": mid } } });
    tg2.handle_update(&t.e.desk, &bot, &u).await;
    assert!(to_curator(&t, "взлом").is_none());
}

#[tokio::test]
async fn curator_turn_from_telegram_replies() {
    use crate::claude_api::{ChatItem, SessionEvent};
    let t = start(true).await;
    let mid = send_telegram(&t, json!({ "text": "Вопрос: мержить?" })).await.unwrap()["message_id"].as_i64().unwrap();
    let own = t.fake.message(OWNER, "да, мержи", Some(mid));
    wait(|| to_curator(&t, "[из Telegram] да, мержи").is_some(), "реплай у куратора").await;
    let (sid, _) = to_curator(&t, "да, мержи").unwrap();
    let user = |text: &str, queued: Option<bool>| SessionEvent::Item {
        item: ChatItem::User { id: format!("u-{text}-{queued:?}"), ts: "t".into(), text: text.into(), with_context: false, attachments: None, queued },
    };
    // Ход из панели — в Telegram не уходит.
    t.e.fake.emit(&sid, user("из панели", None));
    t.e.fake.finish_turn(&sid, "ответ в панель");
    // Сообщение из Telegram в очереди, потом дошло до модели: ответ этого хода — реплаем.
    t.e.fake.emit(&sid, user("[из Telegram] да, мержи", Some(true)));
    t.e.fake.emit(&sid, user("[из Telegram] да, мержи", None));
    t.e.fake.finish_turn(&sid, "Влила, задача #5 в Done.\n- ветка удалена");
    wait(|| t.fake.calls("sendMessage").iter().any(|b| b["reply_parameters"]["message_id"] == own), "ответ реплаем").await;
    let replies: Vec<Value> = t.fake.calls("sendMessage").into_iter().filter(|b| b["reply_parameters"]["message_id"] == own).collect();
    assert_eq!(replies.len(), 1);
    let text = replies[0]["text"].as_str().unwrap();
    assert!(text.contains("Куратор · Mega") && text.contains("Влила, задача #5 в Done.") && text.contains("ветка удалена"), "{text}");
    assert!(!t.fake.calls("sendMessage").iter().any(|b| b["text"].as_str().unwrap_or("").contains("ответ в панель")));
    // На ответ куратора тоже можно ответить реплаем.
    let reply_id = t.e.desk.telegram.st.lock().unwrap().outbox.last().map(|o| o.message_id).unwrap();
    t.fake.message(OWNER, "спасибо", Some(reply_id));
    wait(|| to_curator(&t, "[из Telegram] спасибо").is_some(), "второй реплай").await;
}

/// Владелец в панели: новая карточка ждёт, решённая в панели так и не приходит; ушёл — приходит.
/// `send_telegram` куратора не уходит, кроме явной просьбы и хода, начатого из Telegram.
#[tokio::test]
async fn owner_at_panel_holds_cards_and_curator_messages() {
    let t = start(true).await;
    let tg = t.e.desk.telegram.clone();
    tg.owner_ping();
    let a = add(&t, req("h1", "make held", false));
    add(&t, req("h2", "make later", false));
    tg.reconcile(&t.e.desk).await;
    assert!(!card_text(&t, "make held") && !card_text(&t, "make later"), "владелец в панели — не шлём");
    let r = crate::approvals::decide_as(&t.e.desk, &a.id, Decision::Deny, "ui".into()).await;
    assert!(r.status().is_success());
    let r = send_telegram(&t, json!({ "text": "итог в панели" })).await.unwrap();
    assert_eq!(r["sent"], false, "{r}");
    assert!(!card_text(&t, "итог в панели"));
    send_telegram(&t, json!({ "text": "просил сам", "owner_asked": true })).await.unwrap();
    assert!(card_text(&t, "просил сам"));
    // Ход из Telegram: его сообщения уходят и при владельце в панели.
    t.e.desk.telegram.tg_turns.lock().unwrap().insert("mega".into());
    send_telegram(&t, json!({ "text": "ход из телеграма" })).await.unwrap();
    assert!(card_text(&t, "ход из телеграма"));
    // Ушёл (пинг старый) — нерешённая уходит, решённая — нет.
    tg.owner_active_at.store(1, std::sync::atomic::Ordering::SeqCst);
    tg.reconcile(&t.e.desk).await;
    assert!(card_text(&t, "make later") && !card_text(&t, "make held"));
    let day = tg.status_json()["sentDay"].clone();
    assert_eq!((day["card"].as_u64(), day["curator"].as_u64()), (Some(1), Some(2)), "{day}");
}
