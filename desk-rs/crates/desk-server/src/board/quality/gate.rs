//! Прогон ворот: этапы, итог (`Gate`), автопуть и путь куратора.

use super::*;

// ---------- ворота ----------

enum Gate {
    Pass,
    /// Проверки или ревью: (вид, причина, сообщение агенту) — считается в `returns`.
    Return(&'static str, String, String),
    /// Конфликт с базой или незакоммиченное: (причина, сообщение агенту) — считается в `merge_attempts`.
    Conflict(String, String),
    Stop(String),
    /// Правки защищённых путей ждут владельца (`protected.rs`).
    Owner(Vec<String>),
    /// Прогон опоздал: задача уже в Done или ворота начаты заново — результат только в журнале.
    Stale(String),
    /// Проверка упала, потому что исчезла рабочая папка: не возврат, задача стоит на месте.
    Lost(String),
}

fn save_run(desk: &Desk, pid: &str, id: &str, f: impl FnOnce(&mut QualityRun)) {
    let _ = desk.board.update_task(pid, id, |t| {
        let mut run = t.quality.clone().unwrap_or_default();
        f(&mut run);
        t.quality = Some(run);
    });
}

/// Прогон ворот: синхронизация с базой, проверки, независимое ревью. Только в worktree задачи.
async fn gate(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str) -> Gate {
    let pid = ctx.id.as_str();
    let q = QualityConfig::for_project(desk, pid);
    let Ok(t) = desk.board.task(pid, id) else { return Gate::Pass };
    if !q.presync && q.checks.is_empty() && q.review.mode == ReviewMode::Off && !super::super::visual::configured(desk, pid) && super::super::protected::patterns(desk, pid).is_empty() && !super::super::conventions::gate_on(desk, ctx, &t) {
        return Gate::Pass;
    }
    let (Some(repo), Some(base), Some(wt)) = (t.repo.clone(), t.base_branch.clone(), t.worktree.clone()) else { return Gate::Pass };
    let wt = PathBuf::from(wt);
    // Никогда в основном дереве: worktree должен существовать и не совпадать с репозиторием.
    let canon = |p: &Path| std::fs::canonicalize(p).ok();
    if !wt.join(".git").exists() || canon(&wt).is_none() || canon(&wt) == canon(Path::new(&repo)) || ctx.repos.iter().any(|(_, r)| canon(Path::new(r)) == canon(&wt)) {
        return Gate::Stop(format!("нет worktree задачи ({}) — проверки негде прогнать, основное дерево не трогаю", wt.display()));
    }
    let _ = desk.board.update_task(pid, id, |t| {
        t.phase_status = Some(CHECKING.into());
        t.phase_at = Some(store::now());
    });
    changed(desk, pid);
    let attempt = super::super::gate_resume::begin(desk, pid, id, if q.presync { "presync" } else { "checks" });
    save_run(desk, pid, id, |r| {
        r.at = store::now();
        r.status = "running".into();
        r.presync = None;
        r.checks.clear();
        r.review = None;
    });
    let result = gate_steps(desk, ctx, &t, &wt, &base, &q).await;
    // Пока шли проверки, задачу могли влить (куратор, владелец) или начать ворота заново: такой
    // результат не применяется и не трогает состояние нового прогона — только запись в журнал.
    if let Err(why) = desk.board.task(pid, id).map_err(|e| format!("{e:#}")).and_then(|t| super::super::gate_resume::current(&t, attempt)) {
        let what = match &result {
            Gate::Pass => "прошли".to_string(),
            Gate::Return(_, w, _) | Gate::Conflict(w, _) | Gate::Stop(w) | Gate::Lost(w) | Gate::Stale(w) => w.clone(),
            Gate::Owner(files) => format!("защищённые пути: {}", files.join(", ")),
        };
        desk.board.log(pid, id, "gate", &format!("ворота (попытка {attempt}) закончились поздно: {why} — итог «{}» не применён", store::clip(&what, 300)));
        changed(desk, pid);
        return Gate::Stale(why);
    }
    let status = match &result {
        Gate::Pass => "ok",
        Gate::Conflict(..) => "conflict",
        Gate::Owner(..) => "owner",
        Gate::Lost(..) | Gate::Stale(..) => "interrupted",
        _ => "fail",
    };
    save_run(desk, pid, id, |r| r.status = status.into());
    // Прошли — дальше слияние (этап `merge` держится до его конца); иначе ворот больше нет.
    match &result {
        Gate::Pass => super::super::gate_resume::stage(desk, pid, id, "merge"),
        _ => super::super::gate_resume::clear(desk, pid, id),
    }
    // Фаза снова «готова»: возврат или слияние дальше ставят свою.
    let _ = desk.board.update_task(pid, id, |t| {
        if t.phase_status.as_deref() == Some(CHECKING) {
            t.phase_status = Some("ready".into());
        }
    });
    changed(desk, pid);
    result
}

/// Имя репозитория задачи из `repos` проекта (по пути); одно-репозиторный проект — его имя или пусто.
pub fn repo_name(ctx: &ProjectCtx, t: &Task) -> String {
    if let Some(n) = t.repo_name.clone().filter(|n| !n.is_empty()) {
        return n;
    }
    let path = t.repo.as_deref().unwrap_or_default();
    ctx.repos.iter().find(|(_, p)| p == path).or(ctx.repos.first().filter(|_| ctx.repos.len() == 1)).map(|(n, _)| n.clone()).unwrap_or_default()
}

async fn gate_steps(desk: &Arc<Desk>, ctx: &ProjectCtx, t: &Task, wt: &Path, base: &str, q: &QualityConfig) -> Gate {
    let (pid, id) = (ctx.id.as_str(), t.id.as_str());
    if q.presync {
        match presync(wt, base, &super::super::conventions::sync_message(desk, ctx, t, base)).await {
            Presync::Ok(what) => {
                desk.board.log(pid, id, "presync", &what);
                save_run(desk, pid, id, |r| r.presync = Some(what));
            }
            Presync::Conflict(why, extra) => {
                desk.board.log(pid, id, "presync", &why);
                save_run(desk, pid, id, |r| r.presync = Some(why.clone()));
                return Gate::Conflict(why, extra);
            }
        }
    }
    // Коммиты ветки задачи по правилам её репозитория (`conventions/`).
    if let Some((why, extra)) = super::super::conventions::gate_check(desk, ctx, t, wt, base).await {
        return Gate::Return("conventions", why, extra);
    }
    let diff = diff_info(wt, base).await;
    // Защищённые пути (`protected.rs`): без согласия владельца дальше не идём.
    let held = super::super::protected::pending(desk, pid, id, &diff.files);
    if !held.is_empty() {
        return Gate::Owner(held);
    }
    let mut results = Vec::new();
    let checks = q.checks_for(&repo_name(ctx, t));
    if !checks.is_empty() {
        super::super::gate_resume::stage(desk, pid, id, "checks");
        let env = task_env(desk, pid, wt);
        for c in &checks {
            let r = if !c.only_if.is_empty() && !any_match(&c.only_if, &diff.files) {
                CheckResult { name: c.name.clone(), command: c.command.clone(), ok: true, skipped: true, ..CheckResult::default() }
            } else {
                let track = |pgid: i32, on: bool| super::super::gate_resume::track_pgid(desk, pid, id, pgid, on);
                let (r, failed) = run_check_with_retries(wt, c, &env, q.flaky_retries, track).await;
                for f in &failed {
                    let how = if r.ok { "упала, перезапуск на том же коммите" } else { "упала, перезапуск" };
                    desk.board.log(pid, id, "check", &format!("{} — {how}\n{}", check_line(f), tail(&f.tail, 800)));
                }
                if r.flaky {
                    let first = failed.first().map(check_line).unwrap_or_default();
                    desk.board.log(pid, id, "check-flaky", &format!("{}: нестабильна — {first}, со второй попытки прошла; считаю прошедшей", c.name));
                    super::super::flaky::record(desk, pid, id, &c.name);
                }
                r
            };
            let line = check_line(&r);
            desk.board.log(pid, id, "check", &if r.ok { line } else { format!("{line}\n{}", tail(&r.tail, 1500)) });
            let lost = r.cwd_lost;
            results.push(r.clone());
            save_run(desk, pid, id, |run| run.checks.push(r));
            if lost {
                return Gate::Lost(format!("проверка «{}» прервана: рабочая папка задачи ({}) исчезла, пока шла проверка", c.name, wt.display()));
            }
        }
        if let Some(f) = results.iter().find(|r| !r.ok && !r.skipped) {
            return Gate::Return("check", format!("проверка «{}» не прошла", f.name), failed_checks_text(&results));
        }
    }
    // Снимки «до»/«после» (`visual.rs`): не получились — как упавшая проверка; разница — ревьюеру.
    let visual = super::super::visual::run(desk, pid, t, wt, base, &diff.files, &task_env(desk, pid, wt)).await;
    if let Some(l) = super::super::visual::line(&visual) {
        desk.board.log(pid, id, "visual", &l);
    }
    if let Some((why, extra)) = visual.fail.clone() {
        return Gate::Return("check", why, extra);
    }
    let needed = match q.review.mode {
        ReviewMode::Off => None,
        ReviewMode::Always => Some("всегда".to_string()),
        ReviewMode::Big if diff.lines > q.review.big_lines => Some(format!("дифф {} строк > {}", diff.lines, q.review.big_lines)),
        ReviewMode::Big if any_match(&q.review.sensitive, &diff.files) => Some("задеты чувствительные файлы".to_string()),
        ReviewMode::Big if visual.over => Some("снимки интерфейса изменились".to_string()),
        ReviewMode::Big => None,
    };
    if visual.over && q.review.mode == ReviewMode::Off {
        super::super::visual::to_curator(desk, ctx, id, &visual).await;
    }
    if let Some(why) = needed {
        super::super::gate_resume::stage(desk, pid, id, "review");
        let t = desk.board.task(pid, id).unwrap_or_else(|_| t.clone());
        let r = independent_review(desk, ctx, &t, wt, base, q, &results, &visual).await;
        super::super::qa::on_review(desk, pid, &t, &r).await;
        let model = r.model.clone().unwrap_or_else(|| "модель по умолчанию".into());
        let line = match (&r.note, r.ok) {
            (Some(note), _) => format!("ревью не состоялось ({why}; {model}): {note} — слияние не держит"),
            (None, true) => format!("ревью ({why}; {model}): ok, {}{}", r.severity, if r.problems.is_empty() { String::new() } else { format!(" — {}", r.problems.join("; ")) }),
            (None, false) => format!("ревью ({why}; {model}): отклонено, {} — {}", r.severity, r.problems.join("; ")),
        };
        desk.board.log(pid, id, "review", &line);
        save_run(desk, pid, id, |run| run.review = Some(r.clone()));
        if r.note.is_some() {
            session::curator_note(desk, pid, id, &line, false).await;
        }
        if !r.ok {
            let list = r.problems.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n");
            let extra = format!(
                "Независимое ревью перед слиянием отклонило работу (серьёзность: {}):\n{}\n\nИсправь это, закоммить, прогони проверки и снова доведи задачу до Review.",
                r.severity,
                tail(&list, TAIL_CHARS)
            );
            return Gate::Return("review", format!("независимое ревью: {}", store::clip(&r.problems.join("; "), 300)), extra);
        }
    }
    Gate::Pass
}

/// Автопуть после «ИТОГ: готово»: `true` — можно вливать; иначе задача уже возвращена или встала.
pub async fn gate_auto(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str) -> bool {
    match gate(desk, ctx, id).await {
        Gate::Pass => true,
        Gate::Return(kind, why, extra) => {
            send_back(desk, ctx, id, kind, &why, &extra).await;
            false
        }
        Gate::Conflict(why, extra) => {
            conflict_back(desk, ctx, id, &why, &extra).await;
            false
        }
        Gate::Owner(files) => {
            super::super::protected::hold(desk, ctx, id, &files).await;
            false
        }
        Gate::Stop(why) => {
            engine::stop_auto(desk, &ctx.id, id, &format!("готова, но не проверить: {why}"));
            session::curator_note(desk, &ctx.id, id, &format!("ворота качества: {why}"), true).await;
            false
        }
        Gate::Lost(why) => {
            lost_note(desk, &ctx.id, id, &why).await;
            false
        }
        Gate::Stale(_) => false,
    }
}

/// Проверку прервало исчезновение рабочей папки: в журнал и куратору, без возврата и без движения задачи.
async fn lost_note(desk: &Arc<Desk>, pid: &str, id: &str, why: &str) {
    desk.board.log(pid, id, "gate", &format!("{why} — не возврат, код задачи ни при чём"));
    session::curator_note(desk, pid, id, &format!("{why}. Это не провал кода и не возврат: задача стоит, где была; ворота можно прогнать заново (move_to_done_and_merge)."), super::super::wake::Wake::Act).await;
}

/// Куратор вливает задачу сам (`move_to_done_and_merge`): те же ворота. `Some` — не вливать, ответ куратору.
pub async fn gate_for_curator(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str) -> anyhow::Result<Option<Value>> {
    if ctx.git != GitPolicy::Merge {
        return Ok(None);
    }
    // Ворота этой задачи уже идут (автопуть после «ИТОГ: готово»): второй прогон в том же worktree
    // не начинаем — их итог сам вольёт задачу или вернёт её агенту.
    if let Ok(t) = desk.board.task(&ctx.id, id) {
        if let Some(g) = t.gate.as_ref().filter(|g| t.phase_status.as_deref() == Some(CHECKING) && g.interrupted.is_none()) {
            let why = format!("ворота качества этой задачи уже идут (этап {}, попытка {}) — дождись их итога, второй прогон не начинаю", g.stage, g.attempt);
            return Ok(Some(json!({ "ok": false, "merged": false, "returned": false, "busy": true, "why": why })));
        }
    }
    match gate(desk, ctx, id).await {
        Gate::Pass => Ok(None),
        Gate::Return(kind, why, extra) => {
            send_back(desk, ctx, id, kind, &why, &extra).await;
            Ok(Some(json!({ "ok": false, "merged": false, "returned": true, "why": why })))
        }
        Gate::Conflict(why, extra) => {
            conflict_back(desk, ctx, id, &why, &extra).await;
            Ok(Some(json!({ "ok": false, "merged": false, "returned": true, "why": why })))
        }
        Gate::Owner(files) => {
            super::super::protected::hold(desk, ctx, id, &files).await;
            Ok(Some(super::super::protected::curator_reply(&files)))
        }
        Gate::Stop(why) => anyhow::bail!("Ворота качества: {why}"),
        Gate::Lost(why) => {
            lost_note(desk, &ctx.id, id, &why).await;
            Ok(Some(json!({ "ok": false, "merged": false, "returned": false, "why": format!("{why} — не возврат; прогони ворота заново") })))
        }
        Gate::Stale(why) => Ok(Some(json!({ "ok": false, "merged": false, "returned": false, "why": format!("итог ворот не применён: {why}") }))),
    }
}
