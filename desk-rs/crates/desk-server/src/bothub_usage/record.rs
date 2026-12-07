use super::*;

// ---------- записи ----------

/// Один запрос к BotHub — строка `bothub-YYYY-MM.jsonl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct UsageRecord {
    /// Конец запроса, ISO 8601 UTC.
    pub ts: String,
    /// Модель из запроса (как её назвал CLIProxy).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Модель, которую назвал BotHub в ответе.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Путь после `/v1/`: `chat/completions`, `responses`…
    pub endpoint: String,
    pub stream: bool,
    pub status: u16,
    /// Поток дочитан до конца (клиент не оборвал).
    pub complete: bool,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    /// `usage.cost`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    /// `usage.bothub.caps` (капсы).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_byok: Option<bool>,
    /// id ответа BotHub (`gen-…`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Сессия панели.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Сессия Claude Code (sdkSessionId).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdk_session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Как определена сессия: `header`, `single`, `project`, `none`.
    pub attribution: String,
}

/// Что удалось вытащить из ответа.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub model: Option<String>,
    pub provider: Option<String>,
    pub id: Option<String>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub cost: Option<f64>,
    pub caps: Option<f64>,
    pub is_byok: Option<bool>,
}

impl Found {
    /// Есть ли данные о расходе (токены или деньги).
    pub fn has_usage(&self) -> bool {
        self.cost.is_some() || self.caps.is_some() || self.prompt_tokens.is_some() || self.completion_tokens.is_some() || self.total_tokens.is_some()
    }
}

pub(super) fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|n| n.is_finite())
}

fn count(v: &Value) -> Option<u64> {
    number(v).filter(|n| *n >= 0.0).map(|n| n.round() as u64)
}

fn set<T>(slot: &mut Option<T>, value: Option<T>) {
    if value.is_some() {
        *slot = value;
    }
}

/// Капсы в объекте `{ "caps": … }` (`usage.bothub`, `bothub`, `usage` у музыки).
fn caps_in(v: &Value) -> Option<f64> {
    v.get("caps").and_then(number)
}

/// Разобрать один JSON ответа (тело или чанк SSE) и дополнить `found`: последнее непустое
/// значение главнее. Смотрит `usage`, `response.usage` (Responses API), `usage.bothub`,
/// `bothub` верхнего уровня.
pub fn extract_usage(v: &Value, found: &mut Found) {
    let Some(obj) = v.as_object() else { return };
    let resp = obj.get("response").filter(|r| r.is_object());
    let str_of = |k: &str| obj.get(k).or_else(|| resp.and_then(|r| r.get(k))).and_then(Value::as_str).map(String::from);
    let usage = obj.get("usage").filter(|u| u.is_object()).or_else(|| resp.and_then(|r| r.get("usage")).filter(|u| u.is_object()));
    if let Some(u) = usage {
        let g = |k: &str| u.get(k).and_then(count);
        set(&mut found.prompt_tokens, g("prompt_tokens").or_else(|| g("input_tokens")));
        set(&mut found.completion_tokens, g("completion_tokens").or_else(|| g("output_tokens")));
        set(&mut found.total_tokens, g("total_tokens"));
        let pd = u.get("prompt_tokens_details").or_else(|| u.get("input_tokens_details"));
        set(&mut found.cached_tokens, pd.and_then(|d| d.get("cached_tokens")).and_then(count));
        set(&mut found.cache_write_tokens, pd.and_then(|d| d.get("cache_write_tokens")).and_then(count));
        let cd = u.get("completion_tokens_details").or_else(|| u.get("output_tokens_details"));
        set(&mut found.reasoning_tokens, cd.and_then(|d| d.get("reasoning_tokens")).and_then(count));
        set(&mut found.cost, u.get("cost").and_then(number));
        set(&mut found.is_byok, u.get("is_byok").and_then(Value::as_bool));
        set(&mut found.caps, u.get("bothub").and_then(caps_in).or_else(|| caps_in(u)));
    }
    set(&mut found.caps, obj.get("bothub").and_then(caps_in));
    // Модель и id — только у ответа с данными (у чанков SSE они тоже есть, это не мешает).
    set(&mut found.model, str_of("model"));
    set(&mut found.provider, str_of("provider"));
    set(&mut found.id, str_of("id"));
}

/// Читает ответ по мере пересылки: SSE построчно (`data: {…}`), остальное — целиком в конце.
pub struct Sniffer {
    sse: bool,
    /// Ответ сжат: разбирать нечего.
    encoded: bool,
    buf: Vec<u8>,
    overflow: bool,
    pub found: Found,
}

impl Sniffer {
    pub fn new(sse: bool, encoded: bool) -> Sniffer {
        Sniffer { sse, encoded, buf: Vec::new(), overflow: false, found: Found::default() }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        if self.encoded || self.overflow {
            return;
        }
        if !self.sse {
            if self.buf.len() + chunk.len() > MAX_SNIFF_BODY {
                self.overflow = true;
                self.buf = Vec::new();
            } else {
                self.buf.extend_from_slice(chunk);
            }
            return;
        }
        let mut rest = chunk;
        while let Some(pos) = rest.iter().position(|b| *b == b'\n') {
            if self.buf.is_empty() {
                self.line(&rest[..pos]);
            } else {
                self.buf.extend_from_slice(&rest[..pos]);
                let line = std::mem::take(&mut self.buf);
                self.line(&line);
            }
            rest = &rest[pos + 1..];
        }
        if self.buf.len() + rest.len() > MAX_SSE_LINE {
            self.buf.clear();
        } else {
            self.buf.extend_from_slice(rest);
        }
    }

    fn line(&mut self, line: &[u8]) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(data) = line.strip_prefix(b"data:") else { return };
        // Разбираем только чанки с расходом (обычно один-два на ответ) и первый — ради модели.
        let wanted = contains(data, b"\"usage\"") || contains(data, b"\"bothub\"") || (self.found.model.is_none() && contains(data, b"\"model\""));
        if !wanted {
            return;
        }
        if let Ok(v) = serde_json::from_slice::<Value>(data.trim_ascii()) {
            extract_usage(&v, &mut self.found);
        }
    }

    pub fn finish(&mut self) -> Found {
        if self.sse {
            if !self.buf.is_empty() {
                let line = std::mem::take(&mut self.buf);
                self.line(&line);
            }
        } else if !self.encoded && !self.overflow && !self.buf.is_empty() {
            if let Ok(v) = serde_json::from_slice::<Value>(&self.buf) {
                extract_usage(&v, &mut self.found);
            }
            self.buf = Vec::new();
        }
        std::mem::take(&mut self.found)
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}
