use super::*;

// ---------- разбор ответов ----------

pub(super) fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Ссылка выдачи DuckDuckGo: `//duckduckgo.com/l/?uddg=<url>&rut=…` → `<url>`.
fn ddg_target(href: &str) -> Option<String> {
    let abs = if href.starts_with("//") { format!("https:{href}") } else { href.to_string() };
    let u = url::Url::parse(&abs).ok()?;
    if u.host_str().is_some_and(|h| h.ends_with("duckduckgo.com")) {
        if let Some((_, v)) = u.query_pairs().find(|(k, _)| k == "uddg") {
            return Some(v.into_owned());
        }
        // Реклама и внутренние ссылки DuckDuckGo.
        return None;
    }
    matches!(u.scheme(), "http" | "https").then_some(abs)
}

/// DuckDuckGo показал проверку на робота вместо выдачи.
pub(super) fn ddg_blocked(html: &str) -> bool {
    html.contains("anomaly-modal") || html.contains("bots use DuckDuckGo") || html.contains("challenge-form")
}

/// Выдача `html.duckduckgo.com/html/`.
pub fn parse_ddg_html(html: &str) -> Vec<Hit> {
    let doc = dom_query::Document::from(html);
    let mut out = Vec::new();
    for r in doc.select("div.result").iter() {
        if r.has_class("result--ad") {
            continue;
        }
        let a = r.select("a.result__a").first();
        let Some(url) = a.attr("href").and_then(|h| ddg_target(&h)) else { continue };
        let title = clean(&a.text());
        if title.is_empty() {
            continue;
        }
        out.push(Hit { title, url, snippet: clean(&r.select(".result__snippet").first().text()), date: None });
    }
    out
}

/// Выдача `lite.duckduckgo.com/lite/`: ссылки и описания — соседние строки таблицы.
pub fn parse_ddg_lite(html: &str) -> Vec<Hit> {
    let doc = dom_query::Document::from(html);
    let snippets: Vec<String> = doc.select("td.result-snippet").iter().map(|s| clean(&s.text())).collect();
    let mut out = Vec::new();
    for (i, a) in doc.select("a.result-link").iter().enumerate() {
        let Some(url) = a.attr("href").and_then(|h| ddg_target(&h)) else { continue };
        out.push(Hit { title: clean(&a.text()), url, snippet: snippets.get(i).cloned().unwrap_or_default(), date: None });
    }
    out
}

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().map(clean).unwrap_or_default()
}
fn opt(v: &Value, k: &str) -> Option<String> {
    v[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

pub fn parse_brave(v: &Value) -> Vec<Hit> {
    let list = v["web"]["results"].as_array().cloned().unwrap_or_default();
    list.iter().map(|r| Hit { title: s(r, "title"), url: s(r, "url"), snippet: strip_tags(&s(r, "description")), date: opt(r, "age").or_else(|| opt(r, "page_age")) }).collect()
}

pub fn parse_tavily(v: &Value) -> Vec<Hit> {
    let list = v["results"].as_array().cloned().unwrap_or_default();
    list.iter().map(|r| Hit { title: s(r, "title"), url: s(r, "url"), snippet: s(r, "content"), date: opt(r, "published_date") }).collect()
}

pub fn parse_exa(v: &Value) -> Vec<Hit> {
    let list = v["results"].as_array().cloned().unwrap_or_default();
    list.iter()
        .map(|r| {
            let snippet = r["highlights"].as_array().and_then(|h| h.first()).and_then(Value::as_str).map(clean).unwrap_or_else(|| s(r, "text"));
            Hit { title: s(r, "title"), url: s(r, "url"), snippet, date: opt(r, "publishedDate") }
        })
        .collect()
}

pub fn parse_searxng(v: &Value) -> Vec<Hit> {
    let list = v["results"].as_array().cloned().unwrap_or_default();
    list.iter().map(|r| Hit { title: s(r, "title"), url: s(r, "url"), snippet: s(r, "content"), date: opt(r, "publishedDate") }).collect()
}

/// `<strong>` в описаниях Brave.
fn strip_tags(s: &str) -> String {
    let re = regex::Regex::new(r"<[^>]{1,40}>").unwrap();
    let t = re.replace_all(s, "");
    t.replace("&amp;", "&").replace("&quot;", "\"").replace("&#x27;", "'").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">")
}

pub(super) fn clip_chars(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n).collect();
    out.push('…');
    out
}

fn results_word(n: usize) -> &'static str {
    let (m10, m100) = (n % 10, n % 100);
    if m10 == 1 && m100 != 11 {
        "результат"
    } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
        "результата"
    } else {
        "результатов"
    }
}

/// Текст ответа `web_search`: первая строка — «Поиск «…» — N результатов (провайдер)» (её читает чат).
pub fn format_hits(query: &str, provider: Provider, hits: &[Hit], notes: &[String]) -> String {
    let mut out = format!("Поиск «{}» — {} {} ({})\n", clip_chars(query, 120), hits.len(), results_word(hits.len()), provider.label());
    for n in notes {
        out.push_str(&format!("Примечание: {n}\n"));
    }
    for (i, h) in hits.iter().enumerate() {
        out.push_str(&format!("\n{}. {}\n   {}\n", i + 1, if h.title.is_empty() { &h.url } else { &h.title }, h.url));
        let mut line = clip_chars(&h.snippet, 400);
        if let Some(d) = &h.date {
            line = if line.is_empty() { d.clone() } else { format!("{line} · {d}") };
        }
        if !line.is_empty() {
            out.push_str(&format!("   {line}\n"));
        }
    }
    if hits.is_empty() {
        out.push_str("\nНичего не найдено: переформулируй запрос.\n");
    } else {
        out.push_str("\nПрочитать страницу: mcp__web__fetch_url.\n");
    }
    out
}
