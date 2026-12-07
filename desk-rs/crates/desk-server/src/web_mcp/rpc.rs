use super::*;

impl WebMcp {
    pub fn tools() -> Vec<Value> {
        vec![
            json!({
                "name": "web_search",
                "description": "Web search. Returns a list: title, link, description, date. Page text — via fetch_url.",
                "inputSchema": { "type": "object", "properties": {
                    "query": { "type": "string", "description": "Search query" },
                    "count": { "type": "integer", "minimum": 1, "maximum": 20, "description": "How many results (default 8)" },
                    "freshness": { "type": "string", "enum": ["day", "week", "month", "year"], "description": "Only recent: past day, week, month or year" }
                }, "required": ["query"] },
                "annotations": { "readOnlyHint": true, "openWorldHint": true }
            }),
            json!({
                "name": "fetch_url",
                "description": "Open a page by URL and return its text as markdown (HTML is simplified; text, JSON and XML as is). A long page comes in parts: start_index from the note at the end.",
                "inputSchema": { "type": "object", "properties": {
                    "url": { "type": "string", "description": "http(s) URL" },
                    "max_chars": { "type": "integer", "minimum": 100, "maximum": MAX_CHARS_LIMIT, "description": "How many characters to return (default 20000)" },
                    "start_index": { "type": "integer", "minimum": 0, "description": "Start character (continuing a long page)" },
                    "raw": { "type": "boolean", "description": "Raw HTML, no markdown conversion" }
                }, "required": ["url"] },
                "annotations": { "readOnlyHint": true, "openWorldHint": true }
            }),
        ]
    }

    async fn call(&self, name: &str, args: &Value) -> anyhow::Result<String> {
        let num = |k: &str| args[k].as_u64().or_else(|| args[k].as_str().and_then(|s| s.trim().parse().ok())).map(|n| n as usize);
        match name {
            "web_search" => {
                let q = args["query"].as_str().unwrap_or("");
                let fresh = args["freshness"].as_str().and_then(Freshness::parse);
                self.search(q, num("count").unwrap_or(8), fresh).await
            }
            "fetch_url" => {
                let u = args["url"].as_str().ok_or_else(|| anyhow!("Нужен url"))?;
                self.fetch(u, num("max_chars"), num("start_index").unwrap_or(0), args["raw"].as_bool().unwrap_or(false)).await
            }
            other => bail!("Нет инструмента {other}"),
        }
    }

    /// Один запрос JSON-RPC; `None` — уведомление.
    pub async fn handle(&self, msg: &Value) -> Option<Value> {
        let id = msg.get("id")?;
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").unwrap_or(&Value::Null);
        let ok = |r: Value| json!({ "jsonrpc": "2.0", "id": id, "result": r });
        Some(match method {
            "initialize" => {
                let version = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL);
                ok(json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "slvs-web", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Web search (web_search) and page reading (fetch_url) for any model.",
                }))
            }
            "ping" => ok(json!({})),
            "tools/list" => ok(json!({ "tools": WebMcp::tools() })),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let empty = json!({});
                let args = params.get("arguments").unwrap_or(&empty);
                let (text, is_error) = match self.call(name, args).await {
                    Ok(t) => (t, false),
                    Err(e) => (format!("{e:#}"), true),
                };
                ok(json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
            }
            _ => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("Method not found: {method}") } }),
        })
    }
}

// ---------- маршруты ----------

/// `POST /mcp/web`: только локально и с токеном из `web.json`.
pub async fn route(State(desk): State<Arc<crate::Desk>>, remote: Option<Extension<crate::app::Remote>>, headers: HeaderMap, body: Bytes) -> Response {
    serve(&desk.web_mcp, remote.is_some_and(|Extension(r)| r.0), &headers, &body).await
}

pub async fn serve(web: &WebMcp, remote: bool, headers: &HeaderMap, body: &[u8]) -> Response {
    if remote {
        return (StatusCode::FORBIDDEN, "MCP web — только локально").into_response();
    }
    let token = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("").trim();
    if token.is_empty() || token != web.token() {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "Неверный токен MCP web" }))).into_response();
    }
    let Ok(msg) = serde_json::from_slice::<Value>(body) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }))).into_response();
    };
    match msg {
        Value::Array(list) => {
            let mut out = Vec::new();
            for m in &list {
                if let Some(r) = web.handle(m).await {
                    out.push(r);
                }
            }
            if out.is_empty() { StatusCode::ACCEPTED.into_response() } else { Json(Value::Array(out)).into_response() }
        }
        m => match web.handle(&m).await {
            Some(r) => Json(r).into_response(),
            None => StatusCode::ACCEPTED.into_response(),
        },
    }
}

/// `GET /mcp/web`: поток сервера не поддерживается.
pub async fn route_get() -> Response {
    StatusCode::METHOD_NOT_ALLOWED.into_response()
}

/// `GET /api/web/status`: провайдер, какие ключи есть (без значений), последний поиск.
pub async fn status_route(State(desk): State<Arc<crate::Desk>>) -> Response {
    let d = desk.clone();
    match tokio::task::spawn_blocking(move || d.web_mcp.status()).await {
        Ok(s) => Json(s).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}
