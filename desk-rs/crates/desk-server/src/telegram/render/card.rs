use super::*;

fn kind_label(a: &Approval) -> &'static str {
    match a.kind {
        ApprovalKind::Tool if a.danger => "🔴 Опасное действие",
        ApprovalKind::Tool => "🟡 Разрешение",
        ApprovalKind::Question => "❓ Вопрос агента",
        ApprovalKind::Plan => "📋 План",
        ApprovalKind::Rule => "📌 Правило",
        ApprovalKind::Budget => "💰 Бюджет",
        ApprovalKind::Report => "📰 Отчёт за сутки",
        ApprovalKind::Redmine => "📝 Запись в Redmine",
        ApprovalKind::Digest => "🗂 Нужны решения",
        ApprovalKind::Secret => "🔐 Секретный файл",
        // Новые виды карточек (запись в Redmine и др.) — общая подпись.
        #[allow(unreachable_patterns)]
        _ => "🔔 Нужно решение",
    }
}

/// «Продолжить (+$5.00)» из текста карточки бюджета.
pub(super) fn budget_raise(summary: &str) -> Option<String> {
    let i = summary.find("(+")?;
    let rest = &summary[i + 2..];
    Some(rest[..rest.find(')')?].trim().to_string())
}

/// «Кто: Claude, задача #3 «…» · Running» / «Кто: куратор проекта» / «Задача: <сессия>».
fn who(a: &Approval) -> Option<String> {
    let agent = if a.agent.is_empty() { "Агент" } else { a.agent.as_str() };
    if a.origin == "куратор" {
        return Some(format!("Кто: куратор проекта ({agent})"));
    }
    if !a.origin.is_empty() {
        return Some(format!("Кто: {agent}, задача {}", a.origin));
    }
    let t = a.session_title.trim();
    let t = t.strip_prefix("Задача · ").unwrap_or(t);
    (!t.is_empty()).then(|| format!("Кто: {agent}, сессия «{}»", clip(t, 120)))
}

/// Сообщение о новой карточке. `qs` — вопросы карточки «Нужны решения» (для остальных пусто),
/// `picks` — уже выбранные в Telegram ответы на вопрос агента.
pub fn render(a: &Approval, qs: &[Question], picks: &Picks, danger: DangerMode, panel_url: &str, known: &[&str]) -> Rendered {
    let mut lines = vec![Line(format!("{} · {}", kind_label(a), a.project_name))];
    if matches!(a.kind, ApprovalKind::Tool | ApprovalKind::Question | ApprovalKind::Plan) {
        lines.extend(who(a).map(Line));
        if !a.doing.is_empty() {
            lines.push(Line(format!("Делает: {}", a.doing)));
        }
    } else if !a.session_title.is_empty() && !matches!(a.kind, ApprovalKind::Budget | ApprovalKind::Secret) {
        lines.push(Line(format!("Задача: {}", clip(&a.session_title, 120))));
    }
    let mut rows: Vec<Vec<(String, Act)>> = Vec::new();
    let id = a.id.clone();
    match a.kind {
        ApprovalKind::Tool => {
            let (ask, body, if_allowed) = tool_body(a);
            lines.push(Line(format!("Просит: {} — {ask}", a.tool_name)));
            lines.extend(body);
            let why = if a.why.is_empty() { "правила проекта не пропускают это без вас".to_string() } else { a.why.join("; ") };
            lines.push(Line(format!("Почему спрашивают вас: {}", clip(&why, 600))));
            lines.push(Line(format!("Если разрешить: {if_allowed}.")));
            match (a.danger, danger) {
                (true, DangerMode::Off) => {
                    lines.push(blank());
                    lines.push(Line("Опасное разрешают только в панели.".into()));
                    rows.push(vec![("Отклонить".into(), Act::Decide(id, "deny".into()))]);
                }
                (true, DangerMode::Confirm) => {
                    rows.push(vec![("Разрешить".into(), Act::Decide(id.clone(), "allow".into())), ("Отклонить".into(), Act::Decide(id, "deny".into()))]);
                }
                (false, _) => {
                    // «Разрешать всегда» — отдельной строкой под «Разрешить / Отклонить».
                    let (always, main): (Vec<_>, Vec<_>) = generic_buttons(a).into_iter().partition(|(_, act)| matches!(act, Act::Decide(_, d) if d == "allow_always"));
                    if !always.is_empty() && !a.remember_label.is_empty() {
                        lines.push(Line(format!("«Разрешать всегда» запомнит для проекта: {}", clip(&a.remember_label.join(", "), 300))));
                    }
                    rows.push(main);
                    rows.push(always);
                }
            }
        }
        ApprovalKind::Digest => {
            lines.push(Line(format!("{} — ответьте на каждый:", a.tool_name)));
            for (n, q) in qs.iter().enumerate() {
                let n = n + 1;
                lines.push(blank());
                lines.push(Line(format!("{n}. {}", clip(&q.title, 140))));
                lines.push(Long(q.text.clone()));
                if let Some(ans) = &q.answered {
                    lines.push(Line(format!("✓ {}", clip(ans, 120))));
                    continue;
                }
                match &q.target {
                    Target::Permit { .. } | Target::Protected { .. } => rows.push(vec![
                        (format!("{n}: Разрешить"), Act::Answer(q.id.clone(), "allow".into())),
                        (format!("{n}: Отклонить"), Act::Answer(q.id.clone(), "deny".into())),
                    ]),
                    Target::Plan { .. } | Target::Task { .. } => rows.push(vec![(format!("{n}: Ответить текстом"), Act::Reply(q.id.clone()))]),
                }
            }
            if qs.iter().any(|q| q.answered.is_none() && matches!(q.target, Target::Plan { .. } | Target::Task { .. })) {
                lines.push(blank());
                lines.push(Line("Текстовый ответ — ответом (reply) на это сообщение или кнопкой «Ответить текстом».".into()));
            }
        }
        ApprovalKind::Report => {
            // Короткая версия: первые строки, полностью — в панели.
            let body: Vec<&str> = a.summary.lines().filter(|l| !l.trim().is_empty()).take(8).collect();
            lines.push(blank());
            lines.push(Long(shrink(&body.join("\n"), 700)));
            rows.push(vec![("Прочитано".into(), Act::Decide(id, "allow".into()))]);
        }
        ApprovalKind::Budget => {
            lines.push(Long(a.summary.clone()));
            let raise = budget_raise(&a.summary).map(|r| format!("Продолжить +{r}")).unwrap_or_else(|| "Продолжить".into());
            rows.push(vec![(raise, Act::Decide(id.clone(), "allow".into())), ("Остановить".into(), Act::Decide(id, "deny".into()))]);
        }
        ApprovalKind::Question => {
            let asked = questions(&a.input);
            if asked.is_empty() {
                lines.push(Long(a.summary.clone()));
                lines.push(blank());
                lines.push(Line("Отвечают в панели.".into()));
            } else {
                question_parts(a, &asked, picks, &mut lines, &mut rows);
            }
        }
        ApprovalKind::Plan => {
            let plan = str_in(&a.input, "plan");
            lines.push(blank());
            lines.push(Long(if plan.trim().is_empty() { a.summary.clone() } else { plan.to_string() }));
            lines.push(blank());
            lines.push(Line("Одобряют в панели.".into()));
        }
        ApprovalKind::Secret => {
            lines.push(Line(format!("{} просит записать файл:", a.session_title.trim_start_matches("Просит "))));
            lines.push(Long(a.summary.clone()));
            lines.push(blank());
            lines.push(Line("Значения вводят только в панели — сюда их не пишите.".into()));
            rows.push(vec![("Отклонить".into(), Act::Decide(id, "deny".into()))]);
        }
        // «Разрешать всегда?», запись в Redmine и любой новый вид: заголовок, суть и кнопки его push.
        _ => {
            lines.push(Line(a.title()));
            lines.push(Long(a.summary.clone()));
            rows.push(generic_buttons(a));
        }
    }
    if !panel_url.trim().is_empty() {
        lines.push(blank());
        lines.push(Line(format!("Панель: {}/{}", panel_url.trim().trim_end_matches('/'), a.url)));
    }
    rows.retain(|r| !r.is_empty());
    let text = assemble(lines, known);
    let rows = rows.into_iter().map(|r| r.into_iter().map(|(l, act)| (mask(&l, known), act)).collect()).collect();
    Rendered { text, rows }
}

/// Кнопки как у push на телефоне: любой вид карточки, который знает `push_new_payload`.
fn generic_buttons(a: &Approval) -> Vec<(String, Act)> {
    let payload = crate::approvals::push_new_payload(a);
    payload["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| {
            let action = b["action"].as_str()?;
            matches!(action, "allow" | "deny" | "allow_always").then(|| (b["title"].as_str().unwrap_or(action).to_string(), Act::Decide(a.id.clone(), action.to_string())))
        })
        .collect()
}

/// Итог: «✓ Разрешено (в панели)».
pub fn resolved_line(a: Option<&Approval>) -> String {
    let Some(a) = a else { return "— Больше не ждёт (панель перезапускалась)".into() };
    let what = match a.state {
        ApprovalState::Allowed => "✓ Разрешено",
        ApprovalState::Denied => "✗ Отклонено",
        ApprovalState::Answered => "✓ Отвечено",
        ApprovalState::Expired => "— Больше не ждёт",
        ApprovalState::Pending => "… Ждёт",
    };
    let by = crate::approvals::by_label(a.by.as_deref());
    if by.is_empty() {
        what.to_string()
    } else {
        format!("{what} ({by})")
    }
}
