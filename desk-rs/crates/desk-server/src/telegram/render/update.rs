use super::*;

// ---------- обновление S.L.V.S. ----------

/// Сколько новых коммитов показать в карточке новой версии.
pub const UPDATE_COMMITS: usize = 8;

/// Короткий коммит: «a1b2c3d»; версия готовой сборки («0.1.12») — целиком.
pub fn short(sha: &str) -> &str {
    if sha.contains('.') {
        return sha;
    }
    sha.get(..7).unwrap_or(sha)
}

fn commit_list(commits: &[crate::update::UpdateCommit], total: usize) -> String {
    let mut out: Vec<String> = commits.iter().take(UPDATE_COMMITS).map(|c| format!("• {} {}", short(&c.sha), clip(&c.subject, 100))).collect();
    let shown = commits.len().min(UPDATE_COMMITS);
    if total > shown {
        out.push(format!("…и ещё {}", total - shown));
    }
    out.join("\n")
}

/// Карточка «Новая версия»: версии, коротко коммиты, «Обновить» / «Позже» (или почему кнопкой нельзя).
/// `retry` — прошлое обновление не удалось: кнопка «Повторить».
pub fn update_card(c: &crate::update::CheckResult, blocked: Option<&str>, retry: bool, panel_url: &str, known: &[&str]) -> Rendered {
    if !c.kind.is_empty() && c.kind != "source" {
        return release_card(c, blocked, retry, panel_url, known);
    }
    let mut lines = vec![Line("⬆️ Новая версия S.L.V.S.".into())];
    let to = if c.count > 0 { short(&c.latest) } else { short(&c.head) };
    lines.push(Line(format!("Установлена: {} → новая: {to} (ветка {})", short(&c.current), c.branch)));
    if c.count > 0 {
        lines.push(blank());
        lines.push(Line(format!("Новое в origin ({}):", c.count)));
        lines.push(Long(commit_list(&c.commits, c.count)));
    }
    if c.local_count > 0 {
        lines.push(blank());
        lines.push(Line(format!("Локальные изменения, не установлены ({}):", c.local_count)));
        lines.push(Long(commit_list(&c.local_commits, c.local_count)));
    }
    let mut row = Vec::new();
    lines.push(blank());
    if let Some(b) = blocked {
        lines.push(Line(format!("⚠️ Кнопкой не обновить: {}", clip(b, 300))));
    } else {
        lines.push(Line("Сборка идёт в фоне, потом панель перезапустится; итог придёт сюда.".into()));
        row.push((if retry { "🔄 Повторить" } else { "⬆️ Обновить" }.to_string(), Act::Update));
    }
    row.push(("Позже".to_string(), Act::Later));
    if !panel_url.trim().is_empty() {
        lines.push(blank());
        lines.push(Line(format!("Панель: {}", panel_url.trim())));
    }
    Rendered { text: assemble(lines, known), rows: vec![row] }
}

/// Сколько символов заметок релиза показать в карточке.
const NOTES_IN_CARD: usize = 800;

/// Карточка новой версии готовой сборки: версии, заметки релиза; «Обновить» — если программа ставит
/// сама (Windows, macOS), иначе команда менеджера пакетов.
fn release_card(c: &crate::update::CheckResult, blocked: Option<&str>, retry: bool, panel_url: &str, known: &[&str]) -> Rendered {
    let mut lines = vec![Line(format!("⬆️ Вышла S.L.V.S. {}", c.latest)), Line(format!("Установлена: {} → новая: {}", c.current, c.latest))];
    if !c.notes.is_empty() {
        lines.push(blank());
        lines.push(Long(clip(&c.notes, NOTES_IN_CARD)));
    }
    if !c.release_url.is_empty() {
        lines.push(Line(format!("Релиз: {}", c.release_url)));
    }
    let mut row = Vec::new();
    lines.push(blank());
    if let Some(cmd) = &c.command {
        lines.push(Line("Эту установку обновляет менеджер пакетов — выполните в терминале:".into()));
        lines.push(Code("", cmd.clone()));
    } else if let Some(b) = blocked {
        lines.push(Line(format!("⚠️ Кнопкой не обновить: {}", clip(b, 300))));
    } else {
        lines.push(Line("Скачается файл релиза, сверится sha256, потом установка и перезапуск панели; итог придёт сюда.".into()));
        row.push((if retry { "🔄 Повторить" } else { "⬆️ Обновить" }.to_string(), Act::Update));
    }
    row.push(("Позже".to_string(), Act::Later));
    if !panel_url.trim().is_empty() {
        lines.push(blank());
        lines.push(Line(format!("Панель: {}", panel_url.trim())));
    }
    Rendered { text: assemble(lines, known), rows: vec![row] }
}

/// Карточка с дописанной строкой итога (HTML карточки уже собран; строка — через [`assemble`]).
pub fn with_line(card_html: &str, line: &str, known: &[&str]) -> String {
    format!("{card_html}\n\n{}", assemble(vec![Line(line.to_string())], known))
}

/// Короткое сообщение (ответ на `/update` и т. п.).
pub fn note(text: &str, known: &[&str]) -> String {
    assemble(vec![Long(text.to_string())], known)
}

/// «Панель обновлена до …».
pub fn update_done(from: &str, to: &str, known: &[&str]) -> String {
    assemble(vec![Line(format!("✅ Панель обновлена до {} (была {})", short(to), short(from)))], known)
}

/// Обновление не удалось: ошибка и хвост журнала.
pub fn update_failed(error: &str, tail: &[String], log_path: Option<&str>, known: &[&str]) -> String {
    let mut lines = vec![Line("❌ Обновление S.L.V.S. не удалось".into()), Long(error.to_string())];
    if !tail.is_empty() {
        lines.push(Code("", tail.join("\n")));
    }
    if let Some(p) = log_path {
        lines.push(Line(format!("Журнал: {p}. Работает прежняя версия.")));
    }
    assemble(lines, known)
}
