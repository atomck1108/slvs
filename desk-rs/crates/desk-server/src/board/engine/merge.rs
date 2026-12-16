//! Слияние и Done: влить ветку задачи, убрать worktree, автослияние, дифф и PR/MR.

use super::*;

/// В Done: со слиянием (по политике git) или без; worktree убирается, ветка остаётся.
pub(super) async fn finish(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str, merge: bool, owner: bool) -> anyhow::Result<Value> {
    let t = desk.board.task(&ctx.id, id)?;
    let mut merged = None;
    if merge {
        if ctx.git == GitPolicy::Ask {
            let diff = match (&t.repo, &t.base_branch, &t.branch) {
                (Some(r), Some(base), Some(br)) => gitops::diff_stat(Path::new(r), base, br).await,
                _ => String::new(),
            };
            let who = if owner { "Политика git проекта — ask" } else { "Политика git проекта — ask: куратор не вливает" };
            bail!("{who}: панель не вливает задачу сама. Посмотрите дифф и влейте вручную (или поменяйте git проекта на merge).\n{diff}");
        }
        if let (Some(repo), Some(base), Some(branch)) = (&t.repo, &t.base_branch, &t.branch) {
            let repo = Path::new(repo);
            if let Some(wt) = &t.worktree {
                let dirty = gitops::dirty(Path::new(wt)).await;
                if !dirty.is_empty() {
                    bail!("В worktree задачи незакоммиченные правки ({}): пусть агент закоммитит.", dirty.len());
                }
            }
            if gitops::ahead(repo, base, branch).await > 0 {
                let out = gitops::merge(repo, base, branch, &super::super::conventions::merge_message(desk, ctx, &t)).await?;
                desk.board.log(&ctx.id, id, "merge", &format!("{branch} → {base}"));
                merged = Some(out);
            }
        }
    }
    close_out(desk, ctx, &t).await;
    desk.board.update_task(&ctx.id, id, |t| {
        t.status = "done".into();
        t.phase_status = None;
        t.pending_phase = None;
        t.blocked_reason = None;
        // Сделанное куратором — в Done обычной задачей.
        if t.curator {
            t.curator = false;
            t.frozen = false;
        }
    })?;
    desk.board.log(&ctx.id, id, "move", if merged.is_some() { "→ done (влита)" } else { "→ done" });
    super::super::memory::on_task_done(desk, &ctx.id, id);
    super::super::qa::on_finish(desk, ctx, &t, merged.is_some());
    if merged.is_some() {
        super::super::code_graph_desk::on_merge(desk, &ctx.id);
        super::super::selfproj::on_merge(desk, ctx, &t);
        super::super::rules_review::spawn_check(desk, &ctx.id, "слияние в базу");
    }
    session::curator_note(desk, &ctx.id, id, if merged.is_some() { "влита и в Done" } else { "в Done" }, false).await;
    changed(desk, &ctx.id);
    let (desk2, pid) = (desk.clone(), ctx.id.clone());
    tokio::spawn(async move { schedule(&desk2, &pid).await });
    Ok(json!({ "ok": true, "status": "done", "merged": merged.is_some() }))
}

/// Закрыть сессию и убрать worktree (ветка остаётся; грязный worktree не трогается).
pub(super) async fn close_out(desk: &Arc<Desk>, ctx: &ProjectCtx, t: &Task) {
    // Ворота задачи снимаются, их идущие проверки (другой прогон) гасятся — до уборки worktree:
    // иначе они упадут без папки. Запоздалый итог такого прогона не применяется (`gate_resume::current`).
    let stopped = super::super::gate_resume::stop_checks(desk, &ctx.id, &t.id);
    if stopped > 0 {
        desk.board.log(&ctx.id, &t.id, "gate", &format!("перед уборкой worktree остановлено проверок: {stopped}"));
    }
    if let Some(sid) = &t.session_id {
        if let Some(h) = desk.board.watchers.lock().unwrap().remove(sid) {
            h.abort();
        }
        desk.claude().close_session(sid).await;
    }
    if let (Some(repo), Some(wt)) = (&t.repo, &t.worktree) {
        match gitops::remove_worktree(Path::new(repo), Path::new(wt)).await {
            Ok(()) => {
                let _ = desk.board.update_task(&ctx.id, &t.id, |t| t.worktree = None);
                super::super::warm::on_task_closed(desk, &ctx.id, t);
            }
            Err(e) => desk.board.log(&ctx.id, &t.id, "error", &format!("worktree не убран: {e:#}")),
        }
    }
}

/// Готовая задача: одно уведомление владельцу (не на каждую фазу).
async fn notify_done(desk: &Desk, pid: &str, t: &Task) {
    if !desk.config().board.notify_done {
        return;
    }
    let msg = crate::types::PushMessage {
        title: format!("Готово: #{} {}", t.number, store::clip(&t.title, 60)),
        body: store::clip(t.last_report.as_deref().unwrap_or("Задача влита и закрыта."), 180),
        url: format!("#/p/{pid}/board?task={}", t.number),
        tag: format!("board-done-{pid}-{}", t.id),
    };
    desk.push.notify(&msg, None, false).await;
}

/// Слияние готовой задачи (тот же путь, что «Влить и в Done»). Конфликт или незакоммиченное —
/// агенту новой фазой Running (до `autoMergeRetries` раз).
pub(in super::super) async fn auto_merge(desk: &Arc<Desk>, ctx: &ProjectCtx, t: &Task) {
    let res = finish(desk, ctx, &t.id, true, false).await;
    super::super::gate_resume::clear(desk, &ctx.id, &t.id);
    match res {
        Ok(_) => {
            session::curator_note(desk, &ctx.id, &t.id, "ревью «готово» → влита и в Done (сама)", false).await;
            if let Ok(done) = desk.board.task(&ctx.id, &t.id) {
                notify_done(desk, &ctx.id, &done).await;
            }
        }
        Err(e) => {
            // Основное дерево не на рабочей ветке или с незакоммиченным — это не агенту чинить.
            let text = format!("{e:#}");
            desk.board.metrics.ret(&ctx.id, &t.id, super::super::metrics::RET_MERGE, &text);
            if text.contains("Основное дерево") || text.contains("есть незакоммиченные правки") {
                stop_auto(desk, &ctx.id, &t.id, &format!("готова, но не влить: {text}"));
                session::curator_note(desk, &ctx.id, &t.id, &format!("ревью «готово», но основное дерево не готово к слиянию: {text}"), true).await;
                return;
            }
            let attempts = t.merge_attempts + 1;
            let _ = desk.board.update_task(&ctx.id, &t.id, |x| x.merge_attempts = attempts);
            let base = t.base_branch.clone().unwrap_or_else(|| "рабочую ветку".into());
            if attempts > desk.config().board.auto_merge_retries {
                stop_auto(desk, &ctx.id, &t.id, &format!("не влилась после {} попыток: {e:#}", attempts - 1));
                session::curator_note(desk, &ctx.id, &t.id, &format!("не вливается ({e:#}) — встала, нужен ты или владелец"), true).await;
                return;
            }
            session::curator_note(desk, &ctx.id, &t.id, &format!("слияние не прошло ({e:#}) → агенту на исправление, попытка {attempts}"), super::super::wake::Wake::Act).await;
            let extra = format!(
                "Слияние ветки задачи в {base} не прошло: {e:#}\nВлей {base} в свою ветку (`git merge {base}` в своём worktree), разреши конфликты, закоммить всё, прогони проверки и снова доведи задачу до Review.{}",
                super::super::qa::on_return(desk, &ctx.id, &t.id, super::super::metrics::RET_MERGE, &text).await
            );
            if let Err(e2) = back_to(desk, ctx, &t.id, "running", &extra).await {
                stop_auto(desk, &ctx.id, &t.id, &format!("не вернулась в работу после конфликта: {e2:#}"));
            }
        }
    }
}

/// Дифф задачи против базы: сводка, коммиты сверх базы, незакоммиченное.
pub async fn diff(desk: &Arc<Desk>, pid: &str, id: &str) -> anyhow::Result<Value> {
    let t = desk.board.task(pid, id)?;
    let (Some(repo), Some(base), Some(branch)) = (&t.repo, &t.base_branch, &t.branch) else { bail!("У задачи ещё нет ветки") };
    let repo = Path::new(repo);
    let dirty = match &t.worktree {
        Some(wt) => gitops::dirty(Path::new(wt)).await,
        None => vec![],
    };
    Ok(json!({ "base": base, "branch": branch, "ahead": gitops::ahead(repo, base, branch).await, "stat": gitops::diff_stat(repo, base, branch).await, "dirty": dirty }))
}

/// Открыть PR (`gh`) или MR (`glab`) по хостингу репозитория (только при политике merge: нужен push ветки задачи).
pub async fn open_pr(desk: &Arc<Desk>, pid: &str, id: &str) -> anyhow::Result<Value> {
    let ctx = ctx(desk, pid)?;
    if ctx.git != GitPolicy::Merge {
        bail!("Политика git проекта — ask: панель не пушит ветку и не открывает PR сама");
    }
    let t = desk.board.task(pid, id)?;
    let (Some(repo), Some(base), Some(branch)) = (&t.repo, &t.base_branch, &t.branch) else { bail!("У задачи ещё нет ветки") };
    let repo = Path::new(repo);
    let remote = gitops::remote_name(repo, Some(base)).await;
    gitops::git(repo, &["push", "-u", &remote, branch]).await?;
    // Заголовок и текст — по правилам репозитория задачи (`conventions/`), иначе как раньше.
    let (title, body) = super::super::conventions::pr_text(desk, &ctx, &t);
    // Чем открывать — по хостингу репозитория (настройки проекта или origin): gh у GitHub, glab у GitLab.
    let kind = gitops::remote_kind(repo, ctx.remote(&repo.to_string_lossy())).await;
    let (program, args) = gitops::pr_command(kind, base, branch, &title, &body);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let url = gitops::run(program, repo, &args, Duration::from_secs(120)).await.map_err(|e| {
        anyhow::anyhow!("{e:#}. Репозиторий на {} — нужен {program} с входом (`{program} auth login`); ветка {branch} уже запушена, PR/MR можно открыть и вручную", kind.as_str())
    })?;
    let url = url.lines().rev().find(|l| l.starts_with("http")).unwrap_or("").to_string();
    let number = url.rsplit('/').next().and_then(|n| n.parse::<i64>().ok());
    desk.board.update_task(pid, id, |t| {
        t.pr_url = Some(url.clone()).filter(|u| !u.is_empty());
        t.pr_number = number;
    })?;
    desk.board.log(pid, id, "pr", &url);
    let what = if kind == crate::config::HostKind::Gitlab { "MR" } else { "PR" };
    session::curator_note(desk, pid, id, &format!("открыт {what} {url}"), false).await;
    changed(desk, pid);
    Ok(json!({ "ok": true, "url": url, "number": number }))
}
