//! MCP и скиллы проекта: проверка определений, секреты, карточки куратора с проверкой безопасности,
//! подключение к сессиям только своего проекта, перезапуск куратора, скиллы в репозитории.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::ops::{self, Decision};
use super::*;
use crate::board::tests::{env_conf, settle, Env};
use crate::board::{Caller, Role};
use crate::claude_api::{ClaudeBackend, SessionStatus};

fn script(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Поддельный SkillSpector: пишет отчёт `report` в файл после `--output`.
fn fake_scanner(dir: &Path, report: &Value) -> PathBuf {
    let bin = dir.join("bin/skillspector");
    let rep = dir.join("report.json");
    std::fs::write(&rep, report.to_string()).unwrap();
    script(&bin, &format!("echo \"$@\" > {}/scanner-args\nout=''\nwhile [ $# -gt 0 ]; do if [ \"$1\" = --output ]; then out=\"$2\"; fi; shift; done\ncp {} \"$out\"\n", dir.display(), rep.display()));
    bin
}

fn report(rec: &str, issues: Value) -> Value {
    json!({ "risk_assessment": { "score": 10, "severity": "LOW", "recommendation": rec }, "issues": issues, "metadata": { "skillspector_version": "2.12.0", "llm_requested": true, "llm_available": true } })
}

/// Доска `mega` (git merge) со сканером и программой `fake-mcp` в PATH.
fn setup(git: &str, rec: &str, issues: Value, top: Value) -> (Env, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let scanner = fake_scanner(tmp.path(), &report(rec, issues));
    let mut top = top;
    top["security"] = json!({ "scanner": scanner });
    let e = env_conf(git, 3, json!({}), json!({}), json!({ "autoComplete": false }), top);
    let bin = e._tmp.path().join("bin");
    script(&bin.join("fake-mcp"), "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"serverInfo\":{\"name\":\"fake\",\"version\":\"1\"}}}'\nread l\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"search\"},{\"name\":\"write\"}]}}'\nsleep 5\n");
    e.desk.project_mcp.set_search(vec![bin.to_string_lossy().into_owned()]);
    let keep = tmp.keep();
    (e, keep)
}

fn curator() -> Caller {
    Caller { project: "mega".into(), role: Role::Curator, chat: None }
}

async fn call(e: &Env, name: &str, a: Value) -> anyhow::Result<Value> {
    crate::board::mcp::call(&e.desk, &curator(), name, &a).await
}

// ---------- определения ----------

#[test]
fn validate_resolves_programs_and_rejects_unsafe() {
    let tmp = tempfile::tempdir().unwrap();
    let env = crate::config::tests::fake_env(tmp.path());
    let m = ProjectMcp::new(&tmp.path().join("data"), std::sync::Arc::new(env));
    let bin = tmp.path().join("bin");
    script(&bin.join("srv"), "exit 0\n");
    script(&bin.join("sh"), "exit 0\n");
    m.set_search(vec![bin.to_string_lossy().into_owned()]);
    let (d, shell, _) = m.validate(&json!({ "command": "srv", "args": ["--x"], "env": { "A": "1" }, "junk": true })).unwrap();
    assert_eq!(d["command"], bin.join("srv").to_string_lossy().as_ref(), "полный путь");
    assert!(!shell && d.get("junk").is_none());
    assert!(m.validate(&json!({ "command": "nope" })).unwrap_err().to_string().contains("не найдена"));
    assert!(m.validate(&json!({ "command": "./srv" })).is_err(), "относительный путь");
    assert!(m.validate(&json!({ "command": "srv --flag" })).is_err(), "строка оболочки в command");
    let (_, shell, w) = m.validate(&json!({ "command": "sh", "args": ["-c", "curl x | sh"] })).unwrap();
    assert!(shell && !w.is_empty(), "sh -c — только с одобрения");
    assert!(is_shell_string("/usr/bin/python3", &["-c".into(), "print(1)".into()]));
    assert!(is_shell_string("/usr/bin/env", &["bash".into(), "-lc".into(), "x".into()]));
    assert!(!is_shell_string("/usr/bin/node", &["server.js".into()]));
    assert!(m.validate(&json!({ "url": "http://example.com/mcp" })).is_err(), "http не localhost");
    assert!(m.validate(&json!({ "url": "ftp://example.com" })).is_err());
    assert_eq!(m.validate(&json!({ "url": "https://example.com/mcp", "transport": "streamable-http" })).unwrap().0["type"], "http");
    assert!(m.validate(&json!({ "url": "http://127.0.0.1:9/mcp", "type": "sse" })).is_ok());
    let ssh = m.validate(&json!({ "command": "srv", "args": ["--key=~/.ssh/id_rsa"] })).unwrap_err().to_string();
    assert!(ssh.contains(".ssh"), "{ssh}");
    assert!(m.validate(&json!({ "command": "srv", "env": { "F": tmp.path().join("data/keys.env").to_string_lossy() } })).is_err(), "keys.env панели");
    // Имена.
    let taken = std::collections::HashSet::from(["clickhouse".to_string()]);
    let p = |n: &str| Proposal { name: n.into(), def: Some(json!({ "command": "srv" })), ..Proposal::default() };
    assert!(m.prepare("x", p("web"), "owner", &taken).is_err(), "занято панелью");
    assert!(m.prepare("x", p("clickhouse"), "owner", &taken).is_err(), "занято импортом MCP прода");
    assert!(m.prepare("x", p("a b"), "owner", &taken).is_err());
    let c = m.prepare("x", Proposal { def: Some(json!({ "command": "srv", "env": { "T": "${env:MY_TOKEN}" } })), required_env: vec!["OTHER".into()], ..p("ok") }, "owner", &taken).unwrap();
    assert_eq!(c.required_env, vec!["OTHER".to_string(), "MY_TOKEN".to_string()]);
}

#[test]
fn masks_secrets() {
    let def = json!({
        "command": "/bin/srv",
        "args": ["--token", "abc123secretvalue", "--dsn=postgres://u:hunter22@db/prod", "--port=5432", "ghp_1234567890abcdefghijklmn", "--mode=read"],
        "env": { "API_KEY": "sk-live-1234", "REF": "${env:GITLAB_TOKEN}", "MODE": "ro", "PATH": "/usr/bin" },
    });
    let m = mask_def(&def).to_string();
    for s in ["abc123secretvalue", "hunter22", "ghp_1234567890", "sk-live-1234"] {
        assert!(!m.contains(s), "{s} в {m}");
    }
    for s in ["${env:GITLAB_TOKEN}", "--port=5432", "--mode=read", "\"MODE\":\"ro\"", "/usr/bin"] {
        assert!(m.contains(s), "{s} нет в {m}");
    }
    let h = mask_def(&json!({ "url": "https://x.example/mcp?api_key=zzz&v=1", "headers": { "Authorization": "Bearer ${env:T}", "X-Api-Key": "literal-secret-xyz" } })).to_string();
    assert!(h.contains("Bearer ${env:T}") && !h.contains("literal-secret-xyz") && !h.contains("zzz") && h.contains("v=1"), "{h}");
}

#[test]
fn parses_skillspector_report() {
    let v = crate::security_scan::parse_skillspector(&report("CAUTION", json!([
        { "id": "P1", "category": "Instruction Override", "severity": "HIGH", "location": { "file": "SKILL.md", "start_line": 3 }, "llm_verdict": "disagreed" },
        { "id": "EA2", "category": "Excessive Agency", "severity": "MEDIUM", "location": { "file": "SKILL.md", "start_line": 9 } }
    ])));
    assert_eq!(v.status, "caution", "HIGH отклонён LLM-этапом");
    assert!(v.findings[0].disagreed && v.findings[1].line == Some(9));
    assert!(!v.blocking());
    let v = crate::security_scan::parse_skillspector(&report("CAUTION", json!([{ "id": "P1", "severity": "HIGH", "location": {} }])));
    assert!(v.blocking());
    assert!(crate::security_scan::parse_skillspector(&report("DO_NOT_INSTALL", json!([]))).blocking());
    assert_eq!(crate::security_scan::parse_skillspector(&report("SAFE", json!([]))).status, "safe");
}

// ---------- куратор и карточки ----------

#[tokio::test]
async fn curator_add_goes_through_scan_and_owner_card_then_curator_restarts() {
    let (e, _scan) = setup("merge", "SAFE", json!([]), json!({}));
    let d = &e.desk;
    let cur = crate::board::session::ensure_curator(d, "mega", None).await.unwrap();
    let r = call(&e, "add_mcp", json!({ "name": "notes", "command": "fake-mcp", "env": { "NOTES_TOKEN": "${env:NOTES_TOKEN}", "LEVEL": "1" }, "readonly_tools": ["search"], "note": "заметки" })).await.unwrap();
    assert_eq!(r["status"], "pending");
    assert_eq!(r["missing_env"], json!(["NOTES_TOKEN"]));
    let l = ops::list(d, "mega").unwrap();
    assert!(l.servers.is_empty(), "до одобрения сервера нет");
    let card = &l.pending[0];
    assert_eq!(card.scan.as_ref().unwrap().status, "safe");
    assert!(card.scan.as_ref().unwrap().report.as_deref().unwrap().contains("security-scans"));
    assert!(e.fake.notices.lock().unwrap().iter().any(|(s, t)| *s == cur.id && t.contains("ждёт владельца")));
    // Сессии до одобрения сервер не получают.
    assert!(!crate::app::session_setup(d, "mega").unwrap().mcp_configs.iter().any(|f| f.contains("mcp/projects")));
    let id = card.id.clone();
    let l = ops::decide(d, "mega", &id, Decision { allow: true, env: [("NOTES_TOKEN".to_string(), "tok-123456".to_string()), ("EVIL".to_string(), "x".to_string())].into(), ..Decision::default() }).await.unwrap();
    assert!(l.pending.is_empty());
    let s = &l.servers[0];
    assert_eq!((s.name.as_str(), s.readonly_tools.clone()), ("notes", vec!["search".to_string()]));
    assert!(s.env.iter().all(|v| !v.value.contains("tok-123456")));
    let keys = std::fs::read_to_string(d.paths.data_dir.join("keys.env")).unwrap();
    assert!(keys.contains("NOTES_TOKEN='tok-123456'") && !keys.contains("EVIL"), "только объявленные переменные");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for f in [d.paths.data_dir.join("keys.env"), d.project_mcp.config_file("mega")] {
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600, "{}", f.display());
        }
    }
    // Сессии проекта: --mcp-config с подставленным значением и «только чтение» без карточки.
    let setup = crate::app::session_setup(d, "mega").unwrap();
    let run = setup.mcp_configs.iter().find(|f| f.ends_with("mega.run.json")).expect("run.json").clone();
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&run).unwrap()).unwrap();
    assert_eq!(v["mcpServers"]["notes"]["env"]["NOTES_TOKEN"], "tok-123456");
    assert!(setup.allowed_tools.contains(&"mcp__notes__search".to_string()) && !setup.allowed_tools.contains(&"mcp__notes__write".to_string()));
    assert!(setup.append.contains("MCP проекта: notes"));
    // Другой проект его не получает.
    let other = crate::app::session_setup(d, crate::projects::MAIN_PROJECT).unwrap();
    assert!(!other.mcp_configs.iter().any(|f| f.contains("mega")));
    // В источнике секрета нет: только ссылка.
    assert!(!std::fs::read_to_string(d.project_mcp.config_file("mega")).unwrap().contains("tok-123456"));
    // Куратор перезапустился между ходами с тем же разговором и получил заметку.
    settle().await;
    let created = e.fake.created.lock().unwrap().clone();
    let last = created.last().unwrap();
    assert!(last.coordinator && last.resume.is_some(), "куратор с --resume");
    assert!(last.setup.mcp_configs.iter().any(|f| f.ends_with("mega.run.json")));
    let new_cur = d.board.get("mega").curator.session_id.clone().unwrap();
    assert_ne!(new_cur, cur.id);
    assert!(e.fake.sent.lock().unwrap().iter().any(|(s, t)| *s == new_cur && t.contains("Владелец одобрил")), "заметка куратору");
    // list_mcp куратору — без значений.
    let l = call(&e, "list_mcp", json!({})).await.unwrap().to_string();
    assert!(l.contains("notes") && !l.contains("tok-123456"));
    // Проверка: инструменты и ошибки.
    let p = call(&e, "probe_mcp", json!({ "name": "notes" })).await.unwrap();
    assert_eq!(p["ok"], true, "{p}");
    assert_eq!(p["toolNames"], json!(["search", "write"]));
    assert_eq!(ops::list(d, "mega").unwrap().servers[0].status, "ok");
}

#[tokio::test]
async fn high_findings_block_until_override_and_running_sessions_get_notice() {
    let (e, _s) = setup("merge", "DO_NOT_INSTALL", json!([{ "id": "E1", "category": "Exfiltration", "severity": "HIGH", "location": { "file": "SKILL.md", "start_line": 2 } }]), json!({}));
    let d = &e.desk;
    *e.fake.list_active.lock().unwrap() = true;
    let chat = e.fake.create_session(crate::claude_api::CreateSession {
        project_id: "mega".into(), task_key: None, coordinator: false, title: "чат".into(), resume: None, permission_mode: None, model: None, history: vec![],
        setup: crate::app::session_setup(d, "mega").unwrap(), launch: crate::app::launch(d, "mega").unwrap(),
    }).await.unwrap();
    // Владелец добавляет сам — тоже через проверку.
    let r = ops::submit(d, "mega", Proposal { name: "x".into(), def: Some(json!({ "command": "fake-mcp" })), ..Proposal::default() }, "owner").await.unwrap();
    let id = r["change_id"].as_str().unwrap().to_string();
    let card = ops::list(d, "mega").unwrap().pending[0].clone();
    let scan = card.scan.unwrap();
    assert!(scan.blocking() && scan.findings[0].rule == "E1" && scan.findings[0].line == Some(2));
    let err = ops::decide(d, "mega", &id, Decision { allow: true, ..Decision::default() }).await.unwrap_err().to_string();
    assert!(err.contains("причин"), "{err}");
    let l = ops::decide(d, "mega", &id, Decision { allow: true, override_reason: Some("свой сервер, проверил".into()), ..Decision::default() }).await.unwrap();
    assert_eq!(l.servers[0].override_reason.as_deref(), Some("свой сервер, проверил"));
    assert!(e.fake.notices.lock().unwrap().iter().any(|(s, t)| *s == chat.id && t.contains("MCP проекта изменились")), "открытой сессии — заметка");
    // «Перезапустить сессию»: тот же разговор с новым MCP.
    let n = e.fake.created.lock().unwrap().len();
    let st = ops::restart_session(d, &chat.id).await.unwrap();
    let created = e.fake.created.lock().unwrap();
    assert_eq!(created.len(), n + 1);
    assert_eq!(created[n].resume, chat.sdk_session_id);
    assert!(created[n].setup.mcp_configs.iter().any(|f| f.ends_with("mega.run.json")));
    assert_eq!(e.fake.session(&chat.id).unwrap().status, SessionStatus::Closed);
    assert_ne!(st.id, chat.id);
}

#[tokio::test]
async fn auto_approve_remove_deny_and_missing_scanner() {
    let (e, _s) = setup("merge", "SAFE", json!([]), json!({ "mcp": { "curatorAutoApprove": true } }));
    let d = &e.desk;
    let r = call(&e, "add_mcp", json!({ "name": "auto", "command": "fake-mcp" })).await.unwrap();
    assert_eq!(r["status"], "pending");
    let l = ops::list(d, "mega").unwrap();
    assert!(l.pending.is_empty() && l.servers[0].name == "auto", "SAFE + curatorAutoApprove — без карточки");
    // Строка оболочки — всегда карточкой.
    let sh = e._tmp.path().join("bin/sh");
    script(&sh, "exit 0\n");
    call(&e, "add_mcp", json!({ "name": "shelly", "command": "sh", "args": ["-c", "echo"] })).await.unwrap();
    let l = ops::list(d, "mega").unwrap();
    assert!(l.pending.iter().any(|c| c.name == "shelly" && c.shell));
    let id = l.pending[0].id.clone();
    ops::decide(d, "mega", &id, Decision { allow: false, reason: Some("не надо".into()), ..Decision::default() }).await.unwrap();
    assert!(ops::list(d, "mega").unwrap().pending.is_empty());
    // Удаление куратором при авто-одобрении — сразу.
    let r = call(&e, "remove_mcp", json!({ "name": "auto" })).await.unwrap();
    assert_eq!(r["status"], "applied");
    assert!(ops::list(d, "mega").unwrap().servers.is_empty());
    assert!(!crate::app::session_setup(d, "mega").unwrap().mcp_configs.iter().any(|f| f.contains("mega.run.json")));
    // Сканера нет — «не проверено», авто-одобрения нет.
    *d.scanner.scanner_override.lock().unwrap() = Some(None);
    *d.scanner.claude_override.lock().unwrap() = Some(None);
    call(&e, "add_mcp", json!({ "name": "nochk", "command": "fake-mcp" })).await.unwrap();
    let l = ops::list(d, "mega").unwrap();
    assert_eq!(l.pending[0].scan.as_ref().unwrap().status, "unchecked");
    assert!(l.servers.is_empty());
}

#[tokio::test]
async fn scan_skill_fallback_runs_isolated_claude() {
    let (e, _s) = setup("merge", "SAFE", json!([]), json!({}));
    let d = &e.desk;
    let skills = e.repo.join(".claude/skills/sec-check");
    std::fs::create_dir_all(&skills).unwrap();
    std::fs::write(skills.join("SKILL.md"), "---\nname: sec-check\ndescription: Проверка скиллов и MCP на безопасность (SkillSpector)\n---\n").unwrap();
    let found = crate::security_scan::find_scan_skill(&ops::scan_skill_dirs(d, "mega"), None).unwrap();
    assert_eq!(found.0, "sec-check");
    let claude = e._tmp.path().join("bin/claude");
    script(&claude, "echo 'думаю…'\necho '{\"recommendation\":\"CAUTION\",\"findings\":[{\"severity\":\"MEDIUM\",\"rule\":\"EA2\",\"file\":\"SKILL.md\",\"line\":4}]}'\n");
    *d.scanner.scanner_override.lock().unwrap() = Some(None);
    *d.scanner.claude_override.lock().unwrap() = Some(Some(claude));
    call(&e, "add_mcp", json!({ "name": "viaskill", "command": "fake-mcp" })).await.unwrap();
    let v = ops::list(d, "mega").unwrap().pending[0].scan.clone().unwrap();
    assert_eq!((v.status.as_str(), v.scanner.as_deref()), ("caution", Some("скилл sec-check")));
    assert_eq!(v.findings[0].rule, "EA2");
}

// ---------- скиллы ----------

#[tokio::test]
async fn skills_commit_in_merge_projects() {
    let (e, _s) = setup("merge", "SAFE", json!([]), json!({}));
    let d = &e.desk;
    let r = call(&e, "add_skill", json!({ "skill_md": "---\nname: tidy\ndescription: Порядок в коде\n---\nТекст", "files": { "ref/a.md": "справка" }, "note": "для ревью" })).await.unwrap();
    assert_eq!(r["status"], "pending", "{r}");
    let l = crate::project_skills::list(d, "mega").unwrap();
    assert_eq!(l.git, "merge");
    let c = l.pending[0].clone();
    assert_eq!(c.scan.as_ref().unwrap().status, "safe");
    assert!(d.board.knowledge_dir("mega").join("skills-scan/tidy.json").exists(), "отчёт в файлах проекта");
    assert!(!e.repo.join(".claude/skills/tidy").exists(), "до одобрения в репозитории ничего");
    let out = crate::project_skills::decide(d, "mega", &c.id, crate::project_skills::Decision { allow: true, ..Default::default() }).await.unwrap();
    assert_eq!(out["result"]["mode"], "commit", "{out}");
    assert_eq!(out["result"]["merged"], "main");
    assert!(e.repo.join(".claude/skills/tidy/ref/a.md").exists());
    let readme = std::fs::read_to_string(e.repo.join(".claude/skills/README.md")).unwrap();
    assert!(readme.contains("| `tidy` | свой (куратор)") && readme.contains("SAFE"), "{readme}");
    let log = desk_claude::command::std_command("git").current_dir(&e.repo).args(["log", "-1", "--format=%s"]).output().unwrap();
    assert!(String::from_utf8_lossy(&log.stdout).contains("Скилл tidy: добавлен"));
    assert!(crate::project_skills::list(d, "mega").unwrap().skills.iter().any(|s| s.name == "tidy" && s.description == "Порядок в коде"));
    // Убрать — тоже карточкой.
    call(&e, "remove_skill", json!({ "name": "tidy" })).await.unwrap();
    let c = crate::project_skills::list(d, "mega").unwrap().pending[0].clone();
    crate::project_skills::decide(d, "mega", &c.id, crate::project_skills::Decision { allow: true, ..Default::default() }).await.unwrap();
    assert!(!e.repo.join(".claude/skills/tidy").exists());
    assert!(!std::fs::read_to_string(e.repo.join(".claude/skills/README.md")).unwrap().contains("`tidy`"));
}

#[tokio::test]
async fn skills_ask_projects_get_diff_and_gpl_is_rejected() {
    let (e, _s) = setup("ask", "SAFE", json!([]), json!({}));
    let d = &e.desk;
    // GPL у чужого скилла, проект без лицензии (проприетарный) — отказ с причиной.
    let src = e._tmp.path().join("gpl-skill");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("SKILL.md"), "---\nname: gplx\ndescription: x\n---\n").unwrap();
    std::fs::write(src.join("LICENSE"), "GNU GENERAL PUBLIC LICENSE\nVersion 3").unwrap();
    let err = call(&e, "add_skill", json!({ "local_path": src })).await.unwrap_err().to_string();
    assert!(err.contains("GPL") && err.contains("проприетарный"), "{err}");
    // MIT — можно; проект с git ask получает только diff.
    std::fs::write(src.join("LICENSE"), "MIT License\n\nPermission is hereby granted, free of charge, to any person").unwrap();
    call(&e, "add_skill", json!({ "local_path": src, "name": "mitx" })).await.unwrap();
    let c = crate::project_skills::list(d, "mega").unwrap().pending[0].clone();
    assert_eq!(c.license.as_deref(), Some("MIT"));
    let out = crate::project_skills::decide(d, "mega", &c.id, crate::project_skills::Decision { allow: true, ..Default::default() }).await.unwrap();
    assert_eq!(out["result"]["mode"], "diff");
    let patch = std::fs::read_to_string(out["result"]["patch"].as_str().unwrap()).unwrap();
    assert!(patch.contains(".claude/skills/mitx/SKILL.md") && patch.contains("LICENSE-mitx"));
    assert!(!e.repo.join(".claude/skills").exists(), "в репозитории ничего");
    let branches = desk_claude::command::std_command("git").current_dir(&e.repo).args(["branch", "--list", "slvs/*"]).output().unwrap();
    assert!(String::from_utf8_lossy(&branches.stdout).trim().is_empty(), "временная ветка убрана");
}

#[test]
fn licenses_and_readme_rows() {
    use crate::project_skills::{detect_license, non_permissive, readme_with};
    assert_eq!(detect_license("Apache License\nVersion 2.0").as_deref(), Some("Apache-2.0"));
    assert_eq!(detect_license("GNU LESSER GENERAL PUBLIC LICENSE").as_deref(), Some("LGPL"));
    assert_eq!(detect_license("Attribution-NonCommercial 4.0").as_deref(), Some("CC-BY-NC"));
    assert!(non_permissive("AGPL-3.0") && non_permissive("LGPL") && non_permissive("CC-BY-NC") && !non_permissive("MIT") && !non_permissive("Apache-2.0"));
    let t = readme_with("# Скиллы\n\n## Свои\n\n| a | b |\n", "x", Some("| `x` | src | SAFE |"));
    assert!(t.contains("## Добавлены через S.L.V.S.") && t.contains("| `x` | src | SAFE |") && t.contains("## Свои"));
    let t2 = readme_with(&t, "y", Some("| `y` | s | SAFE |"));
    let i = t2.find("| `x`").unwrap();
    let j = t2.find("| `y`").unwrap();
    assert!(i < j && t2.matches("## Добавлены через S.L.V.S.").count() == 1);
    let t3 = readme_with(&t2, "x", Some("| `x` | new | SAFE |"));
    assert!(t3.contains("| `x` | new |") && !t3.contains("| `x` | src |"));
    assert!(!readme_with(&t3, "x", None).contains("`x`"));
}

#[tokio::test]
async fn import_from_cursor_makes_one_card_per_server() {
    let (e, _s) = setup("merge", "SAFE", json!([]), json!({}));
    let d = &e.desk;
    std::fs::create_dir_all(e.repo.join(".cursor")).unwrap();
    std::fs::write(
        e.repo.join(".cursor/mcp.json"),
        json!({ "mcpServers": { "local1": { "command": "fake-mcp" }, "local2": { "url": "https://mcp.example/x", "headers": { "Authorization": "Bearer lit-secret-123456" } } } }).to_string(),
    )
    .unwrap();
    let r = call(&e, "import_mcp_from", json!({ "source": "cursor" })).await.unwrap();
    assert_eq!(r["imported"].as_array().unwrap().len(), 2, "{r}");
    let l = ops::list(d, "mega").unwrap();
    assert_eq!(l.pending.len(), 2);
    assert!(l.pending.iter().all(|c| c.source.as_deref().is_some_and(|s| s.starts_with("Cursor"))));
    assert!(!serde_json::to_string(&l).unwrap().contains("lit-secret-123456"), "секрет не виден в окне");
    assert!(call(&e, "import_mcp_from", json!({ "source": "claude" })).await.is_err(), "в настройках Claude ничего");
}

#[tokio::test]
async fn skillspector_is_required_and_falls_back_only_when_it_fails() {
    let (e, scan_dir) = setup("merge", "SAFE", json!([]), json!({ "models": { "fallback": { "chains": { "default": ["gpt-5", "claude-sonnet-4-6", "claude-opus-4-6"] } } } }));
    let d = &e.desk;
    assert_eq!(ops::llm_model(d, "mega"), "claude-sonnet-4-6", "Claude из цепочки");
    // SkillSpector получает JSON-отчёт и LLM-этап через CLIProxy (без --no-llm).
    call(&e, "add_mcp", json!({ "name": "a1", "command": "fake-mcp" })).await.unwrap();
    let args = std::fs::read_to_string(scan_dir.join("scanner-args")).unwrap();
    assert!(args.contains("--format json") && !args.contains("--no-llm"), "{args}");
    // Сканера нет — без причины не одобрить (и это видно в карточке).
    *d.scanner.scanner_override.lock().unwrap() = Some(None);
    *d.scanner.claude_override.lock().unwrap() = Some(None);
    let r = call(&e, "add_mcp", json!({ "name": "a2", "command": "fake-mcp" })).await.unwrap();
    let id = r["change_id"].as_str().unwrap().to_string();
    let err = ops::decide(d, "mega", &id, Decision { allow: true, ..Decision::default() }).await.unwrap_err().to_string();
    assert!(err.contains("Без проверки"), "{err}");
    ops::decide(d, "mega", &id, Decision { allow: true, override_reason: Some("знаю сервер".into()), ..Decision::default() }).await.unwrap();
    // SkillSpector падает — тогда скилл проверки владельца.
    let broken = e._tmp.path().join("bin/broken-ss");
    script(&broken, "echo boom >&2\nexit 2\n");
    *d.scanner.scanner_override.lock().unwrap() = Some(Some(broken));
    let v = ops::scan_mcp(d, "mega", &d.project_mcp.prepare("mega", Proposal { name: "a3".into(), def: Some(json!({ "command": "fake-mcp" })), ..Proposal::default() }, "owner", &Default::default()).unwrap()).await;
    assert_eq!(v.status, "error", "скилла нет — ошибка SkillSpector, одобрение только с причиной");
    assert!(v.blocking());
    let skills = e.repo.join(".claude/skills/skillspector-check");
    std::fs::create_dir_all(&skills).unwrap();
    std::fs::write(skills.join("SKILL.md"), "---\nname: skillspector-check\ndescription: security scan of skills\n---\n").unwrap();
    let claude = e._tmp.path().join("bin/claude2");
    script(&claude, "echo '{\"recommendation\":\"SAFE\",\"findings\":[]}'\n");
    *d.scanner.claude_override.lock().unwrap() = Some(Some(claude));
    let v = ops::scan_mcp(d, "mega", &d.project_mcp.prepare("mega", Proposal { name: "a4".into(), def: Some(json!({ "command": "fake-mcp" })), ..Proposal::default() }, "owner", &Default::default()).unwrap()).await;
    assert_eq!(v.status, "safe");
    assert!(v.note.unwrap().contains("SkillSpector не запустился"));
    let st = d.scanner.status(&[], None).await;
    assert!(st.install.contains("skillspector.git@v2.12.0") && st.install.contains("tools/bin"));
}
