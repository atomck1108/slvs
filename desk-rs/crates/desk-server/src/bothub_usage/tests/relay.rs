use super::*;

// ---------- прослойка с поддельным BotHub ----------

#[derive(Default)]
struct Seen {
    bodies: Mutex<Vec<(String, Value, HeaderMap)>>,
}

/// Поддельный OpenAI-шлюз BotHub.
async fn fake_bothub(seen: Arc<Seen>, hits: Arc<AtomicUsize>) -> String {
    async fn chat(
        State((seen, hits)): State<(Arc<Seen>, Arc<AtomicUsize>)>,
        headers: HeaderMap,
        Path(p): Path<String>,
        body: Bytes,
    ) -> Response {
        hits.fetch_add(1, Ordering::SeqCst);
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        seen.bodies.lock().unwrap().push((p.clone(), v.clone(), headers));
        if v["model"] == "broke" {
            return (StatusCode::PAYMENT_REQUIRED, [(header::CONTENT_TYPE, "application/json")], r#"{"error":{"message":"Недостаточно средств","code":402}}"#).into_response();
        }
        if v["stream"] == true {
            let chunks: Vec<&'static str> = vec![
                "data: {\"id\":\"gen-2\",\"model\":\"openai/gpt-5.4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Пр",
                "ивет\"}}]}\n\n",
                "data: {\"id\":\"gen-2\",\"model\":\"openai/gpt-5.4\",\"choices\":[],\"usage\":{\"prompt_tokens\":1000,\"completion_tokens\":50,\"total_tokens\":1050,\"cost\":0.0123,\"bothub\":{\"caps\":777}}}\n\n",
                "data: [DONE]\n\n",
            ];
            let stream = futures::stream::iter(chunks).then(|c| async move {
                tokio::time::sleep(Duration::from_millis(15)).await;
                Ok::<_, std::convert::Infallible>(Bytes::from_static(c.as_bytes()))
            });
            return Response::builder().header(header::CONTENT_TYPE, "text/event-stream").header("x-request-id", "r2").body(Body::from_stream(stream)).unwrap();
        }
        ([(header::CONTENT_TYPE, "application/json"), (HeaderName::from_static("x-request-id"), "r1")], DOC_RESPONSE).into_response()
    }
    async fn models() -> Response {
        Json(json!({"data": [{"id": "gpt-5.4"}]})).into_response()
    }
    let app = Router::new()
        .route("/v1/models", axum::routing::get(models))
        .route("/v1/{*p}", post(chat))
        .with_state((seen, hits));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/v1")
}

struct FakeBackend {
    sessions: Vec<SessionState>,
}

#[async_trait]
impl ClaudeBackend for FakeBackend {
    async fn create_session(&self, _r: CreateSession) -> ClaudeResult<SessionState> {
        Err(ClaudeError::NotImplemented)
    }
    fn session(&self, id: &str) -> Option<SessionState> {
        self.sessions.iter().find(|s| s.id == id).cloned()
    }
    fn subscribe(&self, _id: &str) -> ClaudeResult<SessionEvents> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn send(&self, _id: &str, _m: OutgoingMessage) -> ClaudeResult<()> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn answer(&self, _id: &str, _r: &str, _a: PermissionAnswer) -> ClaudeResult<()> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn interrupt(&self, _id: &str) -> ClaudeResult<()> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn set_mode(&self, _id: &str, _m: PermissionMode) -> ClaudeResult<()> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn close_session(&self, _id: &str) {}
    async fn close_all(&self) {}
    fn active_sessions(&self, _p: Option<&str>, _t: TaskFilter<'_>) -> Vec<SessionState> {
        self.sessions.clone()
    }
    async fn load_history(&self, _s: &str, _c: &str) -> ClaudeResult<Vec<ChatItem>> {
        Ok(vec![])
    }
    fn stored_sessions(&self, _p: &str, _t: Option<&str>) -> Vec<StoredSession> {
        vec![]
    }
    fn find_stored_session(&self, _s: &str) -> Option<StoredSession> {
        None
    }
    fn stored_session_count(&self, _p: &str, _t: &str) -> usize {
        0
    }
}

struct Panel {
    base: String,
    desk: Arc<crate::desk::Desk>,
    _tmp: tempfile::TempDir,
}

async fn panel(upstream: &str, sessions: Vec<SessionState>, remote: bool) -> Panel {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = crate::config::tests::fake_env(tmp.path());
    env.vars.insert("CLIPROXY_KEYS".into(), tmp.path().join("none.env").to_string_lossy().into_owned());
    env.vars.insert("BOTHUB_UPSTREAM".into(), upstream.into());
    let config = json!({"projects": [{"id": "mega", "name": "Gearsmiths"}], "bothubUsage": {"balanceUrl": null}});
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[config]), &env, tmp.path()).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: tmp.path().join("data"), web_dist: tmp.path().join("dist") };
    let desk = crate::desk::Desk::new(paths, cfg, Arc::new(env));
    desk.set_claude(Arc::new(FakeBackend { sessions }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = crate::app::router(desk.clone()).layer(axum::Extension(Remote(remote)));
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap() });
    Panel { base: format!("http://{addr}"), desk, _tmp: tmp }
}

/// Запись пишется в конце потока ответа — ждём её.
async fn wait_records(desk: &crate::desk::Desk, n: usize) -> Vec<UsageRecord> {
    for _ in 0..100 {
        let r = desk.bothub.store.records();
        if r.len() >= n {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    desk.bothub.store.records()
}

#[tokio::test]
async fn relay_non_stream_passthrough_and_usage() {
    let seen = Arc::new(Seen::default());
    let hits = Arc::new(AtomicUsize::new(0));
    let up = fake_bothub(seen.clone(), hits.clone()).await;
    let running = session("s1", "mega", SessionStatus::Running, Some("bothub/gpt-5.4"));
    let p = panel(&up, vec![running], false).await;
    let mut events = p.desk.bus.subscribe();
    let res = reqwest::Client::new()
        .post(format!("{}/relay/bothub/v1/chat/completions?x=1", p.base))
        .header("authorization", "Bearer bh-key")
        .header("accept-encoding", "gzip")
        .json(&json!({"model": "gpt-5.4", "messages": [{"role": "user", "content": "hi"}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["x-request-id"], "r1");
    assert_eq!(res.bytes().await.unwrap(), DOC_RESPONSE.as_bytes(), "клиент получает тело байт в байт");
    {
        let bodies = seen.bodies.lock().unwrap();
        let (path, body, headers) = &bodies[0];
        assert_eq!(path, "chat/completions");
        assert_eq!(body["bothub"], json!({"includeUsage": true}));
        assert_eq!(body["messages"][0]["content"], "hi");
        assert_eq!(headers["authorization"], "Bearer bh-key", "ключ BotHub уходит как есть");
        assert!(headers.get("accept-encoding").is_none_or(|v| v == "identity"));
    }
    let records = wait_records(&p.desk, 1).await;
    assert_eq!(records.len(), 1);
    let r = &records[0];
    assert_eq!((r.cost, r.caps, r.prompt_tokens, r.completion_tokens), (Some(0.00372), Some(1234.5), Some(29), Some(19)));
    assert_eq!((r.model.as_deref(), r.upstream_model.as_deref()), (Some("gpt-5.4"), Some("anthropic/claude-4.7-opus-fast-20260512")));
    assert_eq!((r.session.as_deref(), r.project.as_deref(), r.attribution.as_str()), (Some("s1"), Some("mega"), "single"));
    assert!(!r.stream && r.complete && r.status == 200);
    let ev = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
    assert_eq!(serde_json::to_value(&ev).unwrap(), json!({"type": "bothub-usage", "session": "s1"}));
    // Файл месяца на диске.
    let file = p.desk.paths.data_dir.join("usage").join(format!("bothub-{}.jsonl", Utc::now().format("%Y-%m")));
    assert_eq!(std::fs::read_to_string(file).unwrap().lines().count(), 1);

    // GET /models — без тела, пересылается, не пишется.
    let v: Value = reqwest::get(format!("{}/relay/bothub/v1/models", p.base)).await.unwrap().json().await.unwrap();
    assert_eq!(v["data"][0]["id"], "gpt-5.4");
    assert_eq!(p.desk.bothub.store.records().len(), 1);

    // Сводка для «Лимитов» и запросы сессии.
    let v: Value = reqwest::get(format!("{}/api/bothub/usage", p.base)).await.unwrap().json().await.unwrap();
    assert_eq!(v["today"]["requests"], 1, "{v}");
    assert_eq!(v["month"]["caps"], 1234.5);
    assert_eq!(v["byProject"][0]["label"], "Gearsmiths");
    assert_eq!(v["byModel"][0]["key"], "gpt-5.4");
    assert_eq!(v["recent"][0]["cost"], 0.00372);
    assert_eq!(v["costLabel"], "стоимость BotHub");
    assert_eq!(v["balance"], Value::Null);
    let v: Value = reqwest::get(format!("{}/api/usage/session?ids=nope,sdk-s1", p.base)).await.unwrap().json().await.unwrap();
    assert_eq!(v["bothub"]["records"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["cursor"]["records"], json!([]));
    let v: Value = reqwest::get(format!("{}/api/usage/session?ids=other", p.base)).await.unwrap().json().await.unwrap();
    assert_eq!(v["bothub"]["records"], json!([]));
}

#[tokio::test]
async fn relay_stream_passthrough_and_usage_from_last_chunk() {
    let seen = Arc::new(Seen::default());
    let up = fake_bothub(seen.clone(), Arc::new(AtomicUsize::new(0))).await;
    let p = panel(&up, vec![], false).await;
    let res = reqwest::Client::new()
        .post(format!("{}/relay/bothub/v1/chat/completions", p.base))
        .header(SESSION_HEADER, "sdk-zzz")
        .json(&json!({"model": "gpt-5.4", "stream": true, "messages": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()["content-type"], "text/event-stream");
    // Чанки приходят по мере отправки, а не одним куском в конце.
    let mut stream = res.bytes_stream();
    let mut got = Vec::new();
    let mut pieces = 0;
    while let Some(c) = stream.next().await {
        got.extend_from_slice(&c.unwrap());
        pieces += 1;
    }
    assert!(pieces >= 2, "поток пришёл одним куском");
    let expected = concat!(
        "data: {\"id\":\"gen-2\",\"model\":\"openai/gpt-5.4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Привет\"}}]}\n\n",
        "data: {\"id\":\"gen-2\",\"model\":\"openai/gpt-5.4\",\"choices\":[],\"usage\":{\"prompt_tokens\":1000,\"completion_tokens\":50,\"total_tokens\":1050,\"cost\":0.0123,\"bothub\":{\"caps\":777}}}\n\n",
        "data: [DONE]\n\n"
    );
    assert_eq!(String::from_utf8(got).unwrap(), expected);
    let sent = seen.bodies.lock().unwrap()[0].1.clone();
    assert_eq!(sent["stream_options"], json!({"include_usage": true}));
    assert_eq!(sent["bothub"], json!({"includeUsage": true}));
    let records = wait_records(&p.desk, 1).await;
    let r = &records[0];
    assert_eq!((r.cost, r.caps, r.total_tokens), (Some(0.0123), Some(777.0), Some(1050)));
    assert!(r.stream && r.complete);
    assert_eq!((r.sdk_session.as_deref(), r.session.as_deref(), r.attribution.as_str()), (Some("sdk-zzz"), None, "header"));
}

#[tokio::test]
async fn relay_errors_pass_through() {
    let seen = Arc::new(Seen::default());
    let up = fake_bothub(seen, Arc::new(AtomicUsize::new(0))).await;
    let p = panel(&up, vec![], false).await;
    let res = reqwest::Client::new()
        .post(format!("{}/relay/bothub/v1/chat/completions", p.base))
        .json(&json!({"model": "broke", "messages": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 402);
    assert_eq!(res.text().await.unwrap(), r#"{"error":{"message":"Недостаточно средств","code":402}}"#);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(p.desk.bothub.store.records().is_empty(), "ошибка без usage — не расход");

    // BotHub недоступен — 502 в формате OpenAI.
    let down = panel("http://127.0.0.1:9/v1", vec![], false).await;
    let res = reqwest::Client::new().post(format!("{}/relay/bothub/v1/chat/completions", down.base)).body("{}").send().await.unwrap();
    assert_eq!(res.status(), 502);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["error"]["type"], "slvs_relay_error");
}

#[tokio::test]
async fn relay_is_not_on_remote_listener() {
    let hits = Arc::new(AtomicUsize::new(0));
    let up = fake_bothub(Arc::new(Seen::default()), hits.clone()).await;
    let p = panel(&up, vec![], true).await;
    let res = reqwest::Client::new()
        .post(format!("{}/relay/bothub/v1/chat/completions", p.base))
        .json(&json!({"model": "gpt-5.4", "messages": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}
