use super::*;

impl WebMcp {
    /// `web_search`: выбранный провайдер; ошибка провайдера с ключом — запасной DuckDuckGo с пометкой.
    pub async fn search(&self, query: &str, count: usize, freshness: Option<Freshness>) -> anyhow::Result<String> {
        let query = query.trim();
        if query.is_empty() {
            bail!("Пустой запрос");
        }
        let count = count.clamp(1, 20);
        let keys = self.keys();
        let c = choose(&self.cfg, &keys, &self.env_file());
        let Some(p) = c.provider else { bail!("{}", c.note.unwrap_or_default()) };
        let mut notes: Vec<String> = c.note.into_iter().collect();
        let first = self.search_with(p, &keys, query, count, freshness).await;
        self.remember(Some(p), &first);
        match first {
            Ok(hits) => Ok(format_hits(query, p, &hits, &notes)),
            Err(e) if p != Provider::Duckduckgo => {
                notes.push(format!("{} не ответил ({e:#}) — ищет DuckDuckGo", p.label()));
                let hits = self.search_with(Provider::Duckduckgo, &keys, query, count, freshness).await;
                self.remember(Some(Provider::Duckduckgo), &hits);
                Ok(format_hits(query, Provider::Duckduckgo, &hits.map_err(|e2| anyhow!("{}; DuckDuckGo: {e2:#}", notes.join("; ")))?, &notes))
            }
            Err(e) => Err(e.context(format!(
                "Поиск без ключа не сработал. Надёжнее с ключом: BRAVE_API_KEY, TAVILY_API_KEY или EXA_API_KEY в {}",
                self.env_file().display()
            ))),
        }
    }

    async fn search_with(&self, p: Provider, keys: &Keys, query: &str, count: usize, freshness: Option<Freshness>) -> anyhow::Result<Vec<Hit>> {
        let mut hits = match p {
            Provider::Duckduckgo => self.ddg(query, freshness).await?,
            Provider::Brave => {
                let mut q = vec![("q", query.to_string()), ("count", count.to_string())];
                if let Some(f) = freshness {
                    q.push(("freshness", format!("p{}", &f.word()[..1])));
                }
                let key = keys.get("BRAVE_API_KEY").unwrap_or_default();
                parse_brave(&self.json(self.http.get(&self.upstreams.brave).query(&q).header("X-Subscription-Token", key).header("Accept", "application/json")).await?)
            }
            Provider::Tavily => {
                let mut body = json!({ "query": query, "max_results": count, "search_depth": "basic" });
                if let Some(f) = freshness {
                    body["time_range"] = json!(f.word());
                }
                let key = keys.get("TAVILY_API_KEY").unwrap_or_default();
                parse_tavily(&self.json(self.http.post(&self.upstreams.tavily).bearer_auth(key).json(&body)).await?)
            }
            Provider::Exa => {
                let mut body = json!({ "query": query, "numResults": count, "type": "auto", "contents": { "highlights": { "numSentences": 2 } } });
                if let Some(f) = freshness {
                    body["startPublishedDate"] = json!((chrono::Utc::now() - chrono::Duration::days(f.days())).to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
                }
                let key = keys.get("EXA_API_KEY").unwrap_or_default();
                parse_exa(&self.json(self.http.post(&self.upstreams.exa).header("x-api-key", key).json(&body)).await?)
            }
            Provider::Searxng => {
                let base = keys.get("SEARXNG_URL").unwrap_or_default().trim_end_matches('/');
                let mut q = vec![("q", query.to_string()), ("format", "json".to_string())];
                if let Some(f) = freshness {
                    q.push(("time_range", f.word().to_string()));
                }
                parse_searxng(&self.json(self.http.get(format!("{base}/search")).query(&q)).await?)
            }
        };
        hits.retain(|h| !h.url.is_empty());
        hits.truncate(count);
        Ok(hits)
    }

    async fn json(&self, req: reqwest::RequestBuilder) -> anyhow::Result<Value> {
        let resp = req.send().await.map_err(|e| anyhow!("сеть: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let hint = match status.as_u16() {
                401 | 403 => " — ключ неверный или без доступа",
                402 | 429 => " — кончилась квота или слишком часто",
                _ => "",
            };
            bail!("HTTP {status}{hint}: {}", clip_chars(text.trim(), 200));
        }
        serde_json::from_str(&text).map_err(|e| anyhow!("ответ не JSON: {e}"))
    }

    async fn ddg(&self, query: &str, freshness: Option<Freshness>) -> anyhow::Result<Vec<Hit>> {
        let df = freshness.map_or("", |f| &f.word()[..1]);
        let params = [("q", query), ("kl", "wt-wt"), ("df", df)];
        let mut errors = Vec::new();
        match self.http.post(&self.upstreams.ddg_html).header("User-Agent", BROWSER_UA).form(&params).send().await {
            Ok(r) => {
                let text = r.text().await.unwrap_or_default();
                if ddg_blocked(&text) {
                    errors.push("html: проверка на робота".to_string());
                } else {
                    let hits = parse_ddg_html(&text);
                    if !hits.is_empty() || text.contains("no-results") {
                        return Ok(hits);
                    }
                    errors.push("html: пустая выдача".to_string());
                }
            }
            Err(e) => errors.push(format!("html: {e}")),
        }
        match self.http.get(&self.upstreams.ddg_lite).header("User-Agent", BROWSER_UA).query(&params).send().await {
            Ok(r) => {
                let text = r.text().await.unwrap_or_default();
                if ddg_blocked(&text) {
                    errors.push("lite: проверка на робота".to_string());
                } else {
                    let hits = parse_ddg_lite(&text);
                    if !hits.is_empty() {
                        return Ok(hits);
                    }
                    errors.push("lite: пустая выдача".to_string());
                }
            }
            Err(e) => errors.push(format!("lite: {e}")),
        }
        bail!("DuckDuckGo не отдал выдачу ({})", errors.join("; "))
    }
}
