use super::*;

// ---------- страница → markdown ----------

/// HTML → (заголовок, markdown основной части).
pub fn html_to_markdown(html: &str) -> (String, String) {
    let doc = dom_query::Document::from(html);
    let title = clean(&doc.select("title").first().text());
    doc.select("script, style, noscript, svg, iframe, template, nav, footer, aside, form, button, dialog").remove();
    let pick = ["main", "article", "[role=main]", "body"].iter().map(|sel| doc.select(sel).first()).find(|s| s.exists() && s.text().trim().chars().count() > 200);
    let md = match pick.as_ref().and_then(|s| s.nodes().first().cloned()) {
        Some(node) => node.md(None).to_string(),
        None => doc.md(None).to_string(),
    };
    (title, tidy(&md))
}

/// Лишние пустые строки и пробелы в конце строк.
fn tidy(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut blank = 0;
    for line in md.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_string()
}

/// Кусок текста по символам и пометка, как читать дальше.
pub fn window(text: &str, start: usize, max: usize) -> String {
    let total = text.chars().count();
    if start >= total && total > 0 {
        return format!("[start_index={start} за концом страницы: всего {total} символов]");
    }
    let part: String = text.chars().skip(start).take(max).collect();
    let end = start + part.chars().count();
    if end < total {
        format!("{part}\n\n[Обрезано: показаны символы {start}–{end} из {total}. Дальше: fetch_url с start_index={end}]")
    } else {
        part
    }
}
