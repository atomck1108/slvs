//! Проверки проекта: разница с базой, синхронизация с базой, запуск команд в worktree, повторы.

use super::*;

// ---------- git ----------

pub(super) struct DiffInfo {
    pub(super) files: Vec<String>,
    pub(super) lines: usize,
}

pub(super) async fn diff_info(wt: &Path, base: &str) -> DiffInfo {
    let out = gitops::git(wt, &["diff", "--numstat", &format!("{base}...HEAD")]).await.unwrap_or_default();
    let mut files = Vec::new();
    let mut lines = 0;
    for l in out.lines() {
        let mut it = l.splitn(3, '\t');
        let (a, d, f) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
        lines += a.parse::<usize>().unwrap_or(0) + d.parse::<usize>().unwrap_or(0);
        if !f.is_empty() {
            files.push(f.to_string());
        }
    }
    DiffInfo { files, lines }
}

/// Хвост текста не длиннее `max` знаков (по границе символа).
pub fn tail(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    format!("…{}", text.chars().skip(n - max).collect::<String>())
}

pub(super) enum Presync {
    Ok(String),
    /// Причина и сообщение агенту.
    Conflict(String, String),
}

/// Влить базу в ветку задачи в её worktree; конфликт — слияние отменяется, агенту — что делать.
pub(super) async fn presync(wt: &Path, base: &str, message: &str) -> Presync {
    let dirty = gitops::dirty(wt).await;
    if !dirty.is_empty() {
        return Presync::Conflict(
            format!("в worktree незакоммиченные правки ({})", dirty.len()),
            format!("Перед проверками и слиянием в worktree задачи нашлись незакоммиченные правки ({}): {}. Закоммить всё (или убери лишнее), прогони проверки и снова доведи задачу до Review.", dirty.len(), dirty.iter().take(10).cloned().collect::<Vec<_>>().join(", ")),
        );
    }
    if gitops::git(wt, &["merge-base", "--is-ancestor", base, "HEAD"]).await.is_ok() {
        return Presync::Ok(format!("ветка уже содержит {base}"));
    }
    match gitops::git(wt, &["merge", "--no-edit", "-m", message, base]).await {
        Ok(_) => Presync::Ok(format!("{base} влита в ветку задачи")),
        Err(e) => {
            let files = gitops::git(wt, &["diff", "--name-only", "--diff-filter=U"]).await.unwrap_or_default();
            let _ = gitops::git(wt, &["merge", "--abort"]).await;
            let files: Vec<&str> = files.lines().filter(|l| !l.trim().is_empty()).collect();
            let what = if files.is_empty() { tail(&format!("{e:#}"), 600) } else { files.join(", ") };
            Presync::Conflict(
                format!("конфликт с {base}: {what}"),
                format!(
                    "Слияние ветки задачи с {base} не прошло: перед проверками панель вливает {base} в ветку задачи, и вышел конфликт ({what}). Влей {base} сама (`git merge {base}` в своём worktree), разреши конфликты, закоммить, прогони проверки и снова доведи задачу до Review."
                ),
            )
        }
    }
}

// ---------- проверки ----------

/// Окружение агента задачи: `warmup.env` проекта и `env` из `.claude/settings.local.json` worktree.
pub(crate) fn task_env(desk: &Desk, pid: &str, wt: &Path) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = desk.config().board.warmup.get(pid).map(|w| w.env.clone()).unwrap_or_default();
    let file = wt.join(".claude").join("settings.local.json");
    if let Some(Value::Object(m)) = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|v| v["env"].clone()) {
        for (k, v) in m {
            if let Some(v) = v.as_str() {
                env.retain(|(x, _)| *x != k);
                env.push((k, v.to_string()));
            }
        }
    }
    env
}

/// Прогнать команду проверки в worktree (`sh -c`, своя группа процессов — по таймауту гасится вся).
pub async fn run_check(wt: &Path, c: &Check, env: &[(String, String)]) -> CheckResult {
    run_check_tracked(wt, c, env, |_, _| {}).await
}

/// То же, `on_group(pgid, запущена)` — чтобы группу процессов можно было погасить после перезапуска панели.
pub async fn run_check_tracked(wt: &Path, c: &Check, env: &[(String, String)], on_group: impl Fn(i32, bool)) -> CheckResult {
    use tokio::io::AsyncReadExt;
    let started = Instant::now();
    let mut res = CheckResult { name: c.name.clone(), command: c.command.clone(), ..CheckResult::default() };
    // Windows без Git Bash — cmd.exe: там нет `exec`, stderr сливается скобками.
    let script = if cfg!(windows) && desk_claude::command::git_bash().is_none() { format!("({}) 2>&1", c.command) } else { format!("exec 2>&1\n{}", c.command) };
    let mut cmd = desk_claude::command::shell_command(&script);
    cmd.current_dir(wt).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    // Метка группы проверки: гасить после перезапуска можно только группу с этой меткой.
    cmd.env(super::super::gate_resume::CHECK_MARK, "1");
    for (k, v) in env {
        cmd.env(k, v);
    }
    // Своя сессия и группа (pgid == pid): гасится вся по таймауту, а без управляющего терминала
    // интерактивные оболочки в проверках (`bash -i`) не замирают по SIGTTOU.
    crate::update::new_session(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            res.tail = format!("не запустилась: {e}");
            res.cwd_lost = !wt.is_dir();
            return res;
        }
    };
    let pid = child.id();
    if let Some(p) = pid {
        on_group(p as i32, true);
    }
    let mut out = child.stdout.take();
    let buf = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let buf2 = buf.clone();
    let reader = tokio::spawn(async move {
        let Some(out) = out.as_mut() else { return };
        let mut chunk = [0u8; 8192];
        while let Ok(n) = out.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            let mut b = buf2.lock().unwrap();
            b.extend_from_slice(&chunk[..n]);
            let len = b.len();
            if len > 256 * 1024 {
                b.drain(..len - 128 * 1024);
            }
        }
    });
    match tokio::time::timeout(c.timeout, child.wait()).await {
        Ok(Ok(st)) => {
            res.ok = st.success();
            res.exit = st.code();
        }
        Ok(Err(e)) => res.tail = format!("ошибка ожидания: {e}"),
        Err(_) => {
            res.timed_out = true;
            #[cfg(unix)]
            if let Some(pid) = pid {
                super::super::gate_resume::kill_group(pid as i32);
            }
            let _ = child.kill().await;
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(5), reader).await;
    let text = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    let text = text.trim_end();
    res.tail = if res.tail.is_empty() { tail(text, TAIL_CHARS) } else { format!("{}\n{}", res.tail, tail(text, TAIL_CHARS)) };
    if res.timed_out {
        res.tail = format!("{}\n[таймаут {} с — проверка остановлена]", res.tail, c.timeout.as_secs());
    }
    res.secs = (started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    res.cwd_lost = !res.ok && !res.timed_out && cwd_lost(wt, &res.tail);
    if !res.ok && !res.timed_out && !res.cwd_lost {
        if let Some(red) = super::known_red::only_known(text, &c.known_red) {
            res.ok = true;
            res.known_red = red;
        }
    }
    if let Some(p) = pid {
        on_group(p as i32, false);
    }
    res
}

/// Проверка с перезапуском на том же коммите: упала — ещё раз (до `retries`; таймаут — не больше
/// одного раза, чтобы не растягивать ворота). Прошла со второй попытки — `flaky`.
pub async fn run_check_with_retries(wt: &Path, c: &Check, env: &[(String, String)], retries: u32, on_group: impl Fn(i32, bool)) -> (CheckResult, Vec<CheckResult>) {
    let mut first = run_check_tracked(wt, c, env, &on_group).await;
    let mut failed = Vec::new();
    let mut left = retries;
    // Папки нет — повтор упадёт так же (или пойдёт в чужом, пересозданном дереве).
    while !first.ok && !first.cwd_lost && left > 0 {
        let timeout = first.timed_out;
        left = if timeout { 0 } else { left - 1 };
        let again = run_check_tracked(wt, c, env, &on_group).await;
        failed.push(std::mem::replace(&mut first, again));
        if first.ok {
            first.flaky = true;
        }
    }
    (first, failed)
}

pub(super) fn check_line(r: &CheckResult) -> String {
    if r.skipped {
        return format!("{}: пропущена (нет изменений под onlyIf)", r.name);
    }
    let how = if r.ok && !r.known_red.is_empty() {
        format!("упала только на известных красных ({}) — считаю прошедшей", r.known_red.join(", "))
    } else if r.ok && r.flaky {
        "прошла с повтора (нестабильна)".to_string()
    } else if r.ok {
        "прошла".to_string()
    } else if r.timed_out {
        "таймаут".to_string()
    } else if r.cwd_lost {
        "прервана: рабочая папка задачи исчезла".to_string()
    } else {
        format!("упала (код {})", r.exit.map_or("—".into(), |c| c.to_string()))
    };
    format!("{}: {how} за {} с", r.name, r.secs)
}

/// Сообщение агенту о провалившихся проверках: хвосты вывода в пределах [`TAIL_CHARS`].
pub(super) fn failed_checks_text(results: &[CheckResult]) -> String {
    let failed: Vec<&CheckResult> = results.iter().filter(|r| !r.ok && !r.skipped).collect();
    let per = (TAIL_CHARS / failed.len().max(1)).max(500);
    let mut s = String::from("Проверки панели перед слиянием не прошли:");
    for r in &failed {
        s.push_str(&format!("\n\n### {} (`{}`)\n```\n{}\n```", check_line(r), r.command, tail(&r.tail, per)));
    }
    s.push_str("\n\nПочини, прогони эти проверки сама, закоммить и снова доведи задачу до Review.");
    s
}
