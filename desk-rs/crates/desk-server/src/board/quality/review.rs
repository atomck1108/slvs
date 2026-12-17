//! Независимое ревью: промпт, дифф, вердикт, короткая сессия ревьюера только на чтение.

use super::*;

// ---------- независимое ревью ----------

/// Только чтение: файлы и git без изменений. Режим `dontAsk` — остальное отклоняется без вопроса.
pub const REVIEW_TOOLS: [&str; 8] = ["Read", "Grep", "Glob", "Bash(git diff*)", "Bash(git log*)", "Bash(git show*)", "Bash(git status*)", "Bash(git blame*)"];
const REVIEW_DENY: [&str; 9] = ["Write", "Edit", "MultiEdit", "NotebookEdit", "WebFetch", "WebSearch", "Task", "Bash(git push*)", "Bash(git commit*)"];

/// Ключ сессии ревьюера (не `board:` — это не агент задачи).
pub fn review_key(id: &str) -> String {
    format!("quality-review:{id}")
}

/// Вердикт ревьюера: строго JSON `{ok, problems[], severity}` (можно в блоке кода).
pub fn parse_verdict(text: &str) -> Option<ReviewResult> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    let v: Value = serde_json::from_str(text.get(start..=end)?).ok()?;
    let ok = v["ok"].as_bool()?;
    let problems: Vec<String> = v["problems"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(String::from).or_else(|| (!p.is_null()).then(|| p.to_string()))).collect()).unwrap_or_default();
    let severity = v["severity"].as_str().unwrap_or(if ok { "none" } else { "major" }).to_string();
    Some(ReviewResult { ok, severity, problems, model: None, note: None })
}

/// Дифф для ревьюера: целиком, если влезает; иначе сводка и начала файлов, остальное он читает сам.
async fn review_diff(wt: &Path, base: &str) -> String {
    let range = format!("{base}...HEAD");
    let full = gitops::git(wt, &["diff", &range]).await.unwrap_or_default();
    if full.chars().count() <= DIFF_CHARS {
        return format!("```diff\n{full}\n```");
    }
    let stat = gitops::git(wt, &["diff", "--stat", &range]).await.unwrap_or_default();
    let mut s = format!("Дифф большой — сводка и начала файлов; остальное читай сам (`git diff {range} -- <файл>`, Read).\n```\n{stat}\n```\n");
    let mut used = s.chars().count();
    for part in full.split("\ndiff --git ") {
        if used > DIFF_CHARS {
            break;
        }
        let piece: String = part.chars().take(FILE_DIFF_CHARS).collect();
        let cut = if piece.chars().count() < part.chars().count() { "\n… (дальше — сам)" } else { "" };
        let block = format!("```diff\ndiff --git {}{cut}\n```\n", piece.trim_start_matches("diff --git "));
        used += block.chars().count();
        s.push_str(&block);
    }
    s
}

pub(in crate::board) fn review_prompt(t: &Task, base: &str, diff: &str, checks: &[CheckResult], lang: crate::i18n::Lang) -> String {
    let checks = if checks.is_empty() { "the project has no checks".to_string() } else { checks.iter().map(check_line).collect::<Vec<_>>().join("\n") };
    let acceptance = if t.acceptance.trim().is_empty() { "not set — judge by the title and description".to_string() } else { t.acceptance.trim().to_string() };
    format!(
        "Independent review of the task before merging into {base}. You did not write this code. Working folder: the task worktree (branch {branch}).\n\n\
## Task\n{title}\n\n## Description\n{desc}\n\n## Acceptance criteria\n{acceptance}\n\n## Panel checks\n{checks}\n\n## Changes\n{diff}\n\n\
Check: are the acceptance criteria met; are there obvious bugs, regressions, security holes, unfinished or superfluous parts. Style nits are no reason to reject.\n\
Reply with ONLY JSON on one line, no text around it (problems in {owner_lang}):\n{{\"ok\": true|false, \"problems\": [\"specifically: file, what is wrong, what to do\"], \"severity\": \"none|minor|major|critical\"}}\n\
ok=false only if something must be fixed before merge (severity major or critical).",
        branch = t.branch.as_deref().unwrap_or("?"),
        title = t.title,
        desc = store::clip(t.description.trim(), 4000),
        owner_lang = lang.tr("Russian", "English"),
    )
}

/// Модель ревьюера: из настроек, иначе — другая, чем у агента.
async fn review_model(desk: &Arc<Desk>, pid: &str, t: &Task, q: &QualityConfig) -> Option<String> {
    if let Some(m) = &q.review.model {
        return Some(m.clone());
    }
    let current = current_model(desk, pid, t);
    if let Some(m) = other_model(desk, pid, &t.id, Some(&current), q, false).await {
        return Some(m);
    }
    let def = desk.config().board.default_model.clone();
    (current != def).then_some(def)
}

/// Короткая сессия ревьюера: только чтение, потолок токенов и времени; сессия закрывается в конце.
#[allow(clippy::too_many_arguments)]
pub(super) async fn independent_review(desk: &Arc<Desk>, ctx: &ProjectCtx, t: &Task, wt: &Path, base: &str, q: &QualityConfig, checks: &[CheckResult], visual: &super::super::visual::Outcome) -> ReviewResult {
    let model = review_model(desk, &ctx.id, t, q).await;
    let diff = review_diff(wt, base).await;
    let mut prompt = review_prompt(t, base, &diff, checks, desk.config().lang);
    if !visual.summary.is_empty() {
        prompt = format!("{prompt}\n\n## UI screenshots\n{}", visual.summary);
    }
    let images = visual.images.clone();
    let fail = |note: String| ReviewResult { ok: true, severity: "none".into(), problems: vec![], model: model.clone(), note: Some(note) };
    let launch = match crate::app::launch(desk, &ctx.id) {
        Ok(l) => l,
        Err(e) => return fail(format!("нет запуска Claude: {}", e.message())),
    };
    let out_cap = (q.review.max_tokens / 2).clamp(4_000, 32_000);
    let setup = SessionSetup {
        cwd: wt.to_string_lossy().into_owned(),
        additional_directories: vec![],
        append: format!("You are an independent reviewer of an S.L.V.S. board task: you only read (Read, Grep, Glob, git diff/log/show) and change nothing. The answer is a strict JSON verdict, as the message asks. {}", crate::projects::language_rule(desk.config().lang)),
        allowed_tools: REVIEW_TOOLS.iter().map(|s| s.to_string()).collect(),
        disallowed_tools: REVIEW_DENY.iter().map(|s| s.to_string()).collect(),
        trusted_roots: vec![],
        trust_doubtful: false,
        read_only_roots: vec![],
        git_merge: Some(false),
        mcp_configs: vec![],
        effort: Some("medium".into()),
        non_claude_disallowed_tools: vec![],
        env: vec![("CLAUDE_CODE_MAX_OUTPUT_TOKENS".into(), out_cap.to_string())],
        settings: None,
        limits: None,
    };
    let backend = desk.claude();
    let st = match backend
        .create_session(CreateSession {
            project_id: ctx.id.clone(),
            task_key: Some(review_key(&t.id)),
            coordinator: false,
            title: format!("Ревью · {}", t.title),
            resume: None,
            permission_mode: Some(PermissionMode::DontAsk),
            model: model.clone(),
            history: vec![],
            setup,
            launch,
        })
        .await
    {
        Ok(s) => s,
        Err(e) => return fail(format!("сессия ревьюера не запустилась: {e}")),
    };
    let sid = st.id.clone();
    super::super::gate_resume::review_session(desk, &ctx.id, &t.id, Some(sid.clone()));
    let mut res = async {
        let mut rx = backend.subscribe(&sid).map_err(|e| format!("{e}"))?;
        backend
            .send(&sid, OutgoingMessage { display_text: format!("▶ Независимое ревью задачи «{}» перед слиянием в {base}", t.title), with_context: false, prompt, images, attachments: vec![] })
            .await
            .map_err(|e| format!("{e}"))?;
        let deadline = Instant::now() + q.review.timeout;
        let mut last = String::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let ev = match tokio::time::timeout(left, rx.recv()).await {
                Err(_) => return Err(format!("таймаут {} с", q.review.timeout.as_secs())),
                Ok(None) => return Err("сессия ревьюера закрылась".into()),
                Ok(Some(ev)) => ev,
            };
            let items = match ev {
                SessionEvent::Snapshot { .. } => continue,
                SessionEvent::State { state } => {
                    if state.context_tokens.is_some_and(|n| n > q.review.max_tokens) {
                        let _ = backend.interrupt(&sid).await;
                        return Err(format!("превышен лимит {} токенов", q.review.max_tokens));
                    }
                    continue;
                }
                SessionEvent::Item { item } => vec![item],
                _ => continue,
            };
            for item in items {
                match item {
                    ChatItem::Assistant { text, streaming: false, parent_id: None, .. } => last = text,
                    ChatItem::Permission { id, status: PermissionStatus::Pending, .. } => {
                        let _ = backend.answer(&sid, &id, PermissionAnswer::Deny { message: Some("ревьюер только читает".into()) }).await;
                    }
                    ChatItem::Result { is_error: true, text, .. } => return Err(format!("ход ревьюера с ошибкой: {}", text.unwrap_or_default())),
                    ChatItem::Result { .. } => return parse_verdict(&last).ok_or_else(|| format!("ответ не JSON-вердикт: {}", store::clip(&last, 300))),
                    _ => {}
                }
            }
        }
    }
    .await
    .unwrap_or_else(fail);
    backend.close_session(&sid).await;
    super::super::gate_resume::review_session(desk, &ctx.id, &t.id, None);
    res.model = model;
    if !res.ok && res.problems.is_empty() {
        res.problems.push("ревьюер не назвал замечаний".into());
    }
    res
}
