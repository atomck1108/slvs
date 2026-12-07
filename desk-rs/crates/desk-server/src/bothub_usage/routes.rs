use super::*;

// ---------- маршруты ----------

/// `ANY /relay/bothub/v1/{*rest}` — только с этого компьютера.
pub async fn relay_route(State(desk): State<AppState>, Path(rest): Path<String>, req: Request) -> Response {
    let remote = req.extensions().get::<Remote>().map(|r| r.0).unwrap_or(false);
    let loopback = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| crate::app::client_ip(Some(&c.0)).is_some_and(|ip| ip.is_loopback()))
        .unwrap_or(true);
    if remote || !loopback {
        return (StatusCode::NOT_FOUND, "Not Found").into_response();
    }
    let (parts, body) = req.into_parts();
    let body = match axum::body::to_bytes(body, crate::uploads::MAX_BODY).await {
        Ok(b) => b,
        Err(e) => return relay_error(StatusCode::PAYLOAD_TOO_LARGE, format!("S.L.V.S.: тело запроса не прочитано ({e})")),
    };
    let claude = desk.claude();
    let sessions = claude.active_sessions(None, TaskFilter::Any);
    let header_sdk = parts.headers.get(SESSION_HEADER).and_then(|v| v.to_str().ok()).map(String::from);
    let stored_project = header_sdk.as_deref().and_then(|h| claude.find_stored_session(h)).map(|s| s.project_id);
    let attribution = attribute(header_sdk.as_deref(), &sessions, stored_project, &desk.bothub.config);
    desk.bothub
        .forward(RelayRequest { method: parts.method, path: rest, query: parts.uri.query().map(String::from), headers: parts.headers, body }, attribution)
        .await
}

/// `GET /api/bothub/usage` — сводка для страницы «Лимиты».
pub async fn usage_route(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let fresh = matches!(q.get("fresh").map(String::as_str), Some("1" | "true"));
    let names: HashMap<String, String> = list_projects(&desk.config(), &HashMap::new()).into_iter().map(|p| (p.id, p.name)).collect();
    let records = desk.bothub.store.records();
    let tz = chrono::Local::now().offset().fix();
    let (today, week, month, by_project, by_model, recent) = summarize(&records, Utc::now(), tz, &names, 20);
    let (balance, balance_level) = desk.bothub.check_balance(&*desk.env, fresh).await;
    let cfg = &desk.bothub.config;
    Json(UsageSummary {
        cost_label: cfg.cost_label.clone(),
        caps_label: cfg.caps_label.clone(),
        model_prefix: cfg.model_prefix.clone(),
        relay_path: RELAY_PATH.into(),
        data_dir: desk.bothub.store.dir().to_string_lossy().into_owned(),
        today,
        week,
        month,
        by_project,
        by_model,
        last_at: records.last().map(|r| r.ts.clone()),
        recent,
        balance,
        min_balance: cfg.min_balance,
        balance_level,
        exhausted: desk.provider_health.get("bothub").map(|m| m.info),
    })
    .into_response()
}
