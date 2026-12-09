//! Защищённые пути проекта: файлы, правки которых влияют не только на этот проект (например, общий
//! харнес агентов в клоне S.L.V.S.: `AGENTS.md`, `.claude/**`, `memory/**`…). Агент задачи может их
//! править в своём worktree, но слить такую ветку панель сама не даст: ворота качества (`quality/`)
//! останавливают задачу и шлют владельцу карточку «Нужны решения» со списком файлов. «Разрешить» —
//! ворота идут дальше и задача вливается; «Отклонить» — задача обратно агенту с просьбой убрать эти правки.
//!
//! Настройка — запись проекта `protectedPaths` (`projects.json`, на лету): список шаблонов, как
//! `onlyIf` у проверок (`*`, `**`, `?`). Шаблон с `/` в начале — только от корня репозитория
//! (`/AGENTS.md` — корневой, а не `desk-rs/AGENTS.md`). Пусто — ничего не защищено (как раньше).

use std::sync::Arc;

use serde_json::{json, Value};

use crate::Desk;

use super::decisions::{self, Question, Target};
use super::{engine, session, store, ProjectCtx};

/// Ключ записи проекта; действует на лету.
pub const LIVE_KEY: &str = "protectedPaths";

/// Шаблоны проекта (массив строк или строка через запятую/пробел).
pub fn patterns(desk: &Desk, pid: &str) -> Vec<String> {
    super::tuning::entry(desk, pid).map(|e| from_entry(&e)).unwrap_or_default()
}

pub fn from_entry(entry: &Value) -> Vec<String> {
    let v = &entry[LIVE_KEY];
    let list: Vec<String> = match v {
        Value::Array(a) => a.iter().filter_map(Value::as_str).map(String::from).collect(),
        Value::String(s) => s.split([',', ' ', '\n']).map(String::from).collect(),
        _ => vec![],
    };
    list.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// Подходит ли путь (от корня репозитория) под шаблон.
pub fn matches(pattern: &str, file: &str) -> bool {
    let (rooted, p) = match pattern.trim().strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, pattern.trim()),
    };
    let Some(re) = super::quality::glob_regex(p) else { return false };
    // Шаблон без `/` подходит к имени в любой папке; от корня — только к файлу в корне.
    if rooted && !p.contains('/') && file.contains('/') {
        return false;
    }
    re.is_match(file)
}

/// Файлы из `files`, попадающие под шаблоны.
pub fn touched(patterns: &[String], files: &[String]) -> Vec<String> {
    files.iter().filter(|f| patterns.iter().any(|p| matches(p, f))).cloned().collect()
}

/// Защищённые файлы ветки задачи, на которые ещё нет согласия владельца.
pub fn pending(desk: &Desk, pid: &str, id: &str, files: &[String]) -> Vec<String> {
    let pats = patterns(desk, pid);
    if pats.is_empty() {
        return vec![];
    }
    let ok = desk.board.task(pid, id).map(|t| t.protected_ok).unwrap_or_default();
    touched(&pats, files).into_iter().filter(|f| !ok.contains(f)).collect()
}

/// Строка в промпт агента задачи (пусто — проект ничего не защищает).
pub fn prompt_note(desk: &Desk, pid: &str) -> String {
    let pats = patterns(desk, pid);
    if pats.is_empty() {
        return String::new();
    }
    format!(
        "\nProtected project paths: {}. Edits there affect more than this project: change them only if the task directly requires it — before merge such edits go to the owner for approval (the task waits for the answer). Edit other files freely.",
        pats.join(", ")
    )
}

fn list(files: &[String]) -> String {
    files.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n")
}

/// Ворота нашли защищённые файлы: задача встаёт, владельцу — карточка с файлами (сразу, мимо окна).
pub async fn hold(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str, files: &[String]) {
    let pid = ctx.id.as_str();
    let why = format!("ждёт владельца: правки защищённых путей ({})", files.len());
    let _ = desk.board.update_task(pid, id, |t| {
        t.phase_status = Some("blocked".into());
        t.phase_at = Some(store::now());
        t.blocked_reason = Some(why.clone());
    });
    desk.board.log(pid, id, "protected", &format!("{why}:\n{}", list(files)));
    let Ok(t) = desk.board.task(pid, id) else { return };
    let q = Question::new(
        pid,
        &ctx.name,
        Target::Protected { task: id.into(), files: files.to_vec() },
        format!("Защищённые пути · #{} {}", t.number, store::clip(&t.title, 80)),
        format!("Задача правит файлы, которые влияют на все проекты. Слить?\n{}", list(files)),
    );
    decisions::submit(desk, q, true);
    session::curator_note(desk, pid, id, &format!("{why} — слияние ждёт ответа владельца"), false).await;
    session::changed(desk, pid);
}

/// Вопросы владельцу живут в памяти: после перезапуска панели задачи, что ждали одобрения
/// защищённых путей, спрашивают снова (список файлов — из последней записи `protected` в истории).
pub fn reask_after_restart(desk: &Arc<Desk>) {
    for pid in desk.config().project_ids() {
        let Some(ctx) = super::project_ctx(&desk.config(), &pid) else { continue };
        for t in &desk.board.get(&pid).tasks {
            let waiting = t.phase_status.as_deref() == Some("blocked") && t.quality.as_ref().is_some_and(|q| q.status == "owner") && t.status == "review";
            if !waiting {
                continue;
            }
            let files: Vec<String> = t
                .history
                .iter()
                .rev()
                .find(|h| h.kind == "protected")
                .map(|h| h.text.lines().filter_map(|l| l.strip_prefix("- ")).map(String::from).collect())
                .unwrap_or_default();
            if files.is_empty() {
                continue;
            }
            let q = Question::new(
                &pid,
                &ctx.name,
                Target::Protected { task: t.id.clone(), files: files.clone() },
                format!("Защищённые пути · #{} {}", t.number, store::clip(&t.title, 80)),
                format!("Задача правит файлы, которые влияют на все проекты. Слить?\n{}", list(&files)),
            );
            decisions::submit(desk, q, true);
        }
    }
}

/// Ответ владельца на карточку: разрешил — согласие на эти файлы и ворота заново (дальше слияние);
/// отклонил — задача обратно агенту.
pub async fn answer(desk: &Arc<Desk>, pid: &str, id: &str, files: &[String], allow: bool, text: &str) -> anyhow::Result<String> {
    let ctx = engine::ctx(desk, pid)?;
    let t = desk.board.task(pid, id)?;
    if allow {
        desk.board.update_task(pid, id, |t| {
            for f in files {
                if !t.protected_ok.contains(f) {
                    t.protected_ok.push(f.clone());
                }
            }
            t.phase_status = Some("ready".into());
            t.blocked_reason = None;
        })?;
        desk.board.log(pid, id, "protected", &format!("владелец разрешил правки защищённых путей:\n{}", list(files)));
        if t.status == "review" {
            let d = desk.clone();
            let id = id.to_string();
            tokio::spawn(async move {
                if super::quality::gate_auto(&d, &ctx, &id).await {
                    if let Ok(t) = d.board.task(&ctx.id, &id) {
                        engine::auto_merge(&d, &ctx, &t).await;
                    }
                }
            });
        }
        session::changed(desk, pid);
        return Ok("разрешено".into());
    }
    let why = if text.trim().is_empty() { String::new() } else { format!(" Владелец: {}", text.trim()) };
    let base = t.base_branch.clone().unwrap_or_else(|| "базовой ветки".into());
    let extra = format!(
        "Владелец не одобрил правки защищённых путей проекта (они влияют на все проекты):\n{}\n{why}\nВерни эти файлы как в {base} (`git checkout {base} -- <файл>`), закоммить и снова доведи работу до вердикта «ИТОГ».",
        list(files)
    );
    desk.board.log(pid, id, "protected", &format!("владелец отклонил правки защищённых путей{why}"));
    let _ = desk.board.update_task(pid, id, |t| t.blocked_reason = None);
    engine::back_to(desk, &ctx, id, "running", &extra).await?;
    session::changed(desk, pid);
    Ok("отклонено".into())
}

/// Для ответа куратору, когда он вливает сам (`move_to_done_and_merge`).
pub fn curator_reply(files: &[String]) -> Value {
    json!({ "ok": false, "merged": false, "waitingOwner": true, "why": format!("правки защищённых путей ждут одобрения владельца: {}", files.join(", ")) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooted_and_folder_patterns() {
        let pats: Vec<String> = ["/AGENTS.md", "/CLAUDE.md", ".claude/**", "memory/**", "scripts/**", "/harness.yaml"].iter().map(|s| s.to_string()).collect();
        let files: Vec<String> = [
            "AGENTS.md",
            "desk-rs/AGENTS.md",
            "workspaCE/CLAUDE.md",
            ".claude/skills/verify/SKILL.md",
            "memory/LongTermMEMORY.md",
            "scripts/check_harness.py",
            "desk-rs/scripts/install-linux.sh",
            "harness.yaml",
            "desk-rs/crates/desk-server/src/lib.rs",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(touched(&pats, &files), ["AGENTS.md", ".claude/skills/verify/SKILL.md", "memory/LongTermMEMORY.md", "scripts/check_harness.py", "harness.yaml"]);
        // Без `/` — имя в любой папке.
        assert!(matches("CLAUDE.md", "workspaCE/CLAUDE.md"));
        assert_eq!(from_entry(&json!({ "protectedPaths": "a/**, /b.md" })), ["a/**", "/b.md"]);
        assert!(from_entry(&json!({})).is_empty());
    }
}
