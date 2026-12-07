use super::*;

impl WebMcp {
    /// GET с ручными переходами: каждый адрес проверяется на «не внутренний».
    async fn get(&self, start: url::Url, ua: &str, timeout: Duration) -> anyhow::Result<(url::Url, reqwest::Response)> {
        let mut u = start;
        for _ in 0..=MAX_REDIRECTS {
            if !self.allow_private {
                check_public(&u).await?;
            }
            let resp = self.http.get(u.clone()).header("User-Agent", ua).header("Accept", "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.5").timeout(timeout).send().await?;
            if resp.status().is_redirection() {
                let loc = resp.headers().get("location").and_then(|v| v.to_str().ok()).ok_or_else(|| anyhow!("Переход без Location"))?;
                u = u.join(loc).context("Неверный адрес перехода")?;
                continue;
            }
            return Ok((u, resp));
        }
        bail!("Больше {MAX_REDIRECTS} переходов")
    }

    async fn robots_ok(&self, u: &url::Url) -> anyhow::Result<()> {
        let mut r = u.clone();
        r.set_path("/robots.txt");
        r.set_query(None);
        r.set_fragment(None);
        let Ok((_, resp)) = self.get(r, FETCH_UA, Duration::from_secs(6)).await else { return Ok(()) };
        if !resp.status().is_success() {
            return Ok(());
        }
        let text = resp.text().await.unwrap_or_default();
        let path = match u.query() {
            Some(q) => format!("{}?{q}", u.path()),
            None => u.path().to_string(),
        };
        if robots_allows(&text, &path) {
            Ok(())
        } else {
            bail!("robots.txt сайта запрещает читать {path} роботам. Владелец может отключить проверку: web.fetch.respectRobots = false")
        }
    }

    /// `fetch_url`: страница → markdown (или текст как есть), кусок `start_index..+max_chars`.
    pub async fn fetch(&self, raw_url: &str, max_chars: Option<usize>, start: usize, raw: bool) -> anyhow::Result<String> {
        let u = url::Url::parse(raw_url.trim()).map_err(|e| anyhow!("Неверный адрес «{raw_url}»: {e}"))?;
        if !self.allow_private {
            check_public(&u).await?;
        }
        if self.cfg.respect_robots {
            self.robots_ok(&u).await?;
        }
        let (final_url, mut resp) = self.get(u, FETCH_UA, Duration::from_secs(25)).await.map_err(|e| anyhow!("Не открыть страницу: {e:#}"))?;
        let status = resp.status();
        let ctype = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
        let mut body: Vec<u8> = Vec::new();
        let mut cut = false;
        while let Some(chunk) = resp.chunk().await.map_err(|e| anyhow!("Обрыв при чтении: {e}"))? {
            let room = MAX_BYTES - body.len();
            if chunk.len() >= room {
                body.extend_from_slice(&chunk[..room]);
                cut = true;
                break;
            }
            body.extend_from_slice(&chunk);
        }
        let text = String::from_utf8_lossy(&body).into_owned();
        if !status.is_success() {
            bail!("HTTP {status} для {final_url}: {}", clip_chars(&clean(&html_to_markdown(&text).1), 300));
        }
        let head = text.trim_start();
        let is_html = ctype.contains("html") || (ctype.is_empty() && head.get(..200).unwrap_or(head).to_ascii_lowercase().contains("<html"));
        let textual = is_html || ctype.starts_with("text/") || ctype.contains("json") || ctype.contains("xml") || ctype.contains("javascript") || ctype.is_empty();
        if !textual {
            bail!("{final_url} — не текст ({ctype}): fetch_url читает HTML и текст");
        }
        let (title, content) = if is_html && !raw { html_to_markdown(&text) } else { (String::new(), text) };
        let max = max_chars.unwrap_or(self.cfg.max_chars).clamp(100, MAX_CHARS_LIMIT);
        let mut out = String::new();
        if !title.is_empty() {
            out.push_str(&format!("# {title}\n"));
        }
        out.push_str(&format!("URL: {final_url}\n"));
        if cut {
            out.push_str(&format!("(страница больше {} МБ — прочитано начало)\n", MAX_BYTES / 1024 / 1024));
        }
        out.push('\n');
        out.push_str(&window(&content, start, max));
        Ok(out)
    }
}
