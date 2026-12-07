use super::*;

// ---------- сервис ----------

/// Состояние учёта BotHub в панели.
pub struct Bothub {
    pub config: BothubConfig,
    pub store: UsageStore,
    bus: Bus,
    client: reqwest::Client,
    /// Последний ключ BotHub из запросов CLIProxy — только в памяти, для баланса.
    last_key: Mutex<Option<String>>,
    balance: Mutex<Option<(Instant, Balance)>>,
    /// Отметки «провайдер исчерпан» (`provider_health.rs`): прослойка ставит и снимает отметку BotHub.
    health: Arc<crate::provider_health::ProviderHealth>,
    /// Окружение для ключа баланса (проверка `minBalance` после запросов).
    env: Option<Arc<dyn Env + Send + Sync>>,
}

const HOP_BY_HOP: [&str; 9] =
    ["connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "te", "trailer", "transfer-encoding", "upgrade", "host"];

fn skip_request_header(name: &HeaderName) -> bool {
    let n = name.as_str();
    // Сжатый ответ не разобрать, поэтому просим без сжатия; длину посчитает reqwest.
    HOP_BY_HOP.contains(&n) || n == "content-length" || n == "accept-encoding"
}

fn skip_response_header(name: &HeaderName) -> bool {
    let n = name.as_str();
    HOP_BY_HOP.contains(&n) || n == "content-length"
}

/// Ответ прослойки, когда до BotHub не достучаться: формат ошибок OpenAI.
pub(super) fn relay_error(status: StatusCode, message: String) -> Response {
    (status, Json(json!({ "error": { "message": message, "type": "slvs_relay_error", "code": status.as_u16() } }))).into_response()
}

/// Входящий запрос к прослойке.
pub struct RelayRequest {
    pub method: Method,
    /// Путь после `/v1/`.
    pub path: String,
    pub query: Option<String>,
    pub headers: HeaderMap,
    pub body: Bytes,
}

/// Поток ответа, который по пути отдаёт байты анализатору и в конце пишет запись.
struct Tee {
    inner: BoxStream<'static, Result<Bytes, reqwest::Error>>,
    sniffer: Sniffer,
    done: Option<Box<dyn FnOnce(Found, bool) + Send>>,
}

impl Tee {
    fn finish(&mut self, complete: bool) {
        if let Some(done) = self.done.take() {
            done(self.sniffer.finish(), complete);
        }
    }
}

impl Stream for Tee {
    type Item = Result<Bytes, reqwest::Error>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(b))) => {
                self.sniffer.feed(&b);
                Poll::Ready(Some(Ok(b)))
            }
            Poll::Ready(Some(Err(e))) => {
                self.finish(false);
                Poll::Ready(Some(Err(e)))
            }
            Poll::Ready(None) => {
                self.finish(true);
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for Tee {
    fn drop(&mut self) {
        // Клиент ушёл раньше конца — пишем то, что успели увидеть.
        self.finish(false);
    }
}

impl Bothub {
    pub fn new(
        config: BothubConfig,
        data_dir: &FsPath,
        bus: Bus,
        health: Arc<crate::provider_health::ProviderHealth>,
        env: Option<Arc<dyn Env + Send + Sync>>,
    ) -> Arc<Bothub> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            // Без общего таймаута: ход модели может идти долго. Тишина дольше 10 минут — обрыв.
            .read_timeout(Duration::from_secs(600))
            .build()
            .unwrap_or_default();
        Arc::new(Bothub {
            config,
            store: UsageStore::new(data_dir.join("usage"), "bothub"),
            bus,
            client,
            last_key: Mutex::new(None),
            balance: Mutex::new(None),
            health,
            env,
        })
    }

    /// Переслать запрос в BotHub и вернуть ответ как есть; расход записать, когда ответ кончится.
    pub async fn forward(self: &Arc<Self>, req: RelayRequest, attribution: Attribution) -> Response {
        let started = Instant::now();
        let path = req.path.trim_start_matches('/').to_string();
        let mut url = format!("{}/{}", self.config.upstream, path);
        if let Some(q) = req.query.as_deref().filter(|q| !q.is_empty()) {
            url.push('?');
            url.push_str(q);
        }
        let (new_body, info) = if req.method == Method::POST { prepare_body(&req.body, &path, &self.config) } else { (None, RequestInfo::default()) };
        let body = new_body.map(Bytes::from).unwrap_or(req.body);

        if let Some(key) = req.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) {
            let key = key.trim();
            if !key.is_empty() {
                *self.last_key.lock().unwrap() = Some(key.to_string());
            }
        }
        let mut headers = HeaderMap::new();
        for (name, value) in req.headers.iter() {
            if !skip_request_header(name) {
                headers.append(name.clone(), value.clone());
            }
        }
        let upstream = match self.client.request(req.method.clone(), &url).headers(headers).body(body).send().await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("BotHub: {url}: {e}");
                return relay_error(StatusCode::BAD_GATEWAY, format!("S.L.V.S.: BotHub недоступен ({e})"));
            }
        };
        let status = upstream.status();
        if !status.is_success() {
            tracing::warn!("BotHub: {url}: ответ {status} (модель {:?})", info.model);
            let sse = upstream.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|c| c.to_ascii_lowercase().starts_with("text/event-stream"));
            if !sse {
                // Ошибка BotHub — короткое тело: читаем целиком, узнаём «кончились деньги» и отдаём как есть.
                let mut builder = Response::builder().status(status);
                for (name, value) in upstream.headers().iter() {
                    if !skip_response_header(name) {
                        builder = builder.header(name.clone(), value.clone());
                    }
                }
                let bytes = upstream.bytes().await.unwrap_or_default();
                self.note_error(status.as_u16(), &String::from_utf8_lossy(&bytes), info.model.as_deref());
                return builder.body(Body::from(bytes)).unwrap_or_else(|e| relay_error(StatusCode::BAD_GATEWAY, format!("S.L.V.S.: {e}")));
            }
        }
        let mut builder = Response::builder().status(status);
        let ctype = upstream.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
        let sse = ctype.starts_with("text/event-stream");
        let encoded = upstream.headers().get(header::CONTENT_ENCODING).and_then(|v| v.to_str().ok()).is_some_and(|e| !e.eq_ignore_ascii_case("identity"));
        let header_caps = upstream.headers().get("x-bothub-caps").and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse::<f64>().ok());
        for (name, value) in upstream.headers().iter() {
            if !skip_response_header(name) {
                builder = builder.header(name.clone(), value.clone());
            }
        }
        let mut sniffer = Sniffer::new(sse, encoded);
        sniffer.found.caps = header_caps;
        let me = self.clone();
        let done: Box<dyn FnOnce(Found, bool) + Send> = Box::new(move |found: Found, complete: bool| {
            if !found.has_usage() && (info.model.is_none() || !status.is_success()) {
                return;
            }
            if status.is_success() && complete {
                me.note_ok();
            }
            let record = UsageRecord {
                ts: iso_now(),
                model: info.model,
                upstream_model: found.model,
                provider: found.provider,
                endpoint: path,
                stream: info.stream,
                status: status.as_u16(),
                complete,
                duration_ms: started.elapsed().as_millis() as u64,
                prompt_tokens: found.prompt_tokens,
                completion_tokens: found.completion_tokens,
                total_tokens: found.total_tokens,
                cached_tokens: found.cached_tokens,
                cache_write_tokens: found.cache_write_tokens,
                reasoning_tokens: found.reasoning_tokens,
                cost: found.cost,
                caps: found.caps,
                is_byok: found.is_byok,
                id: found.id,
                session: attribution.session,
                sdk_session: attribution.sdk_session,
                project: attribution.project,
                attribution: attribution.how.to_string(),
            };
            me.record(record);
        });
        let tee = Tee { inner: upstream.bytes_stream().boxed(), sniffer, done: Some(done) };
        builder.body(Body::from_stream(tee)).unwrap_or_else(|e| relay_error(StatusCode::BAD_GATEWAY, format!("S.L.V.S.: {e}")))
    }

    /// Ответ BotHub с ошибкой: кончились деньги (`NOT_ENOUGH_TOKENS`, 402) — отметка «исчерпан».
    fn note_error(&self, status: u16, body: &str, model: Option<&str>) {
        let model = model.map(|m| if m.contains('/') { m.to_string() } else { format!("bothub/{m}") });
        if let Some(info) = desk_claude::exhaustion::detect(body, Some(status as i64), model.as_deref()) {
            let mut info: crate::claude_api::ProviderExhausted = serde_json::from_value(serde_json::to_value(&info).unwrap_or_default()).unwrap_or_else(|_| {
                crate::provider_health::balance_mark(0.0, None)
            });
            // Ответ пришёл от BotHub — это BotHub, что бы ни было в тексте.
            info.provider = "bothub".into();
            info.label = "BotHub".into();
            if self.health.mark(info, crate::provider_health::Source::Error) {
                self.bus.emit(DeskEvent::ProviderHealth);
            }
        }
    }

    /// Удачный ответ BotHub: отметка по ошибке снимается; при `minBalance` — сверить баланс.
    fn note_ok(self: &Arc<Self>) {
        if self.health.clear("bothub", Some(crate::provider_health::Source::Error)) {
            self.bus.emit(DeskEvent::ProviderHealth);
        }
        if self.config.min_balance.is_some() {
            if let Some(env) = self.env.clone() {
                let me = self.clone();
                tokio::spawn(async move {
                    me.check_balance(&*env, false).await;
                });
            }
        }
    }

    /// Баланс и порог `minBalance`: ниже — BotHub исчерпан, выше — отметка снимается.
    pub async fn check_balance(&self, env: &(dyn Env + Send + Sync), fresh: bool) -> (Option<Balance>, Option<crate::provider_health::BalanceLevel>) {
        let balance = self.balance(env, fresh).await;
        let before = self.health.get("bothub");
        let level = crate::provider_health::apply_balance(&self.health, balance.as_ref().and_then(|b| b.caps), self.config.min_balance.map(|n| n as f64));
        if before != self.health.get("bothub") {
            self.bus.emit(DeskEvent::ProviderHealth);
        }
        (balance, level)
    }

    fn record(&self, record: UsageRecord) {
        let session = record.session.clone();
        if let Err(e) = self.store.append(record) {
            tracing::error!("Расход BotHub не записан в {}: {e}", self.store.dir().display());
        }
        self.bus.emit(DeskEvent::BothubUsage { session });
    }

    /// Ключ для баланса: `BOTHUB_API_KEY` (окружение или `keys.env`), иначе последний из запросов.
    fn api_key(&self, env: &dyn Env) -> Option<String> {
        crate::cliproxy::env_or_keys(env, "BOTHUB_API_KEY").or_else(|| self.last_key.lock().unwrap().clone())
    }

    /// Баланс BotHub (кэш 60 с). `None` — не настроен или ключа ещё нет.
    pub async fn balance(&self, env: &(dyn Env + Send + Sync), fresh: bool) -> Option<Balance> {
        let url = self.config.balance_url.clone()?;
        if !fresh {
            if let Some((at, b)) = self.balance.lock().unwrap().as_ref() {
                if at.elapsed() < Duration::from_secs(60) {
                    return Some(b.clone());
                }
            }
        }
        let key = self.api_key(env)?;
        let result = async {
            let res = self.client.get(&url).bearer_auth(key).timeout(Duration::from_secs(10)).send().await.map_err(|e| e.to_string())?;
            let status = res.status();
            let v: Value = res.json().await.map_err(|e| format!("HTTP {status}: {e}"))?;
            if !status.is_success() {
                let msg = v.pointer("/error/message").or_else(|| v.get("message")).or_else(|| v.get("error")).and_then(Value::as_str).unwrap_or("");
                return Err(format!("HTTP {}{}", status.as_u16(), if msg.is_empty() { String::new() } else { format!(": {msg}") }));
            }
            balance_from(&v).ok_or_else(|| "в ответе нет subscription.balance".to_string())
        }
        .await;
        let b = match result {
            Ok(caps) => Balance { caps: Some(caps), error: None, at: iso_now() },
            Err(e) => Balance { caps: None, error: Some(e), at: iso_now() },
        };
        *self.balance.lock().unwrap() = Some((Instant::now(), b.clone()));
        Some(b)
    }
}

/// `subscription.balance` профиля (в swagger — число, в капсах).
pub fn balance_from(v: &Value) -> Option<f64> {
    for p in ["/subscription/balance", "/user/subscription/balance", "/data/subscription/balance", "/balance"] {
        if let Some(n) = v.pointer(p).and_then(number) {
            return Some(n);
        }
    }
    None
}
