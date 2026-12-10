use chrono::{Duration, Utc};

use super::redact::Redactor;
use super::*;
use crate::failover::Cooldown;
use crate::tools_setup::{RunState, Status, Tool};

fn tool(key: &'static str, found: bool, optional: bool) -> Tool {
    Tool { key, label: key, found, path: None, version: None, hint: format!("поставьте {key}"), installable: true, optional }
}

fn setup(tools: Vec<Tool>) -> Status {
    Status { os: "linux", can_install: true, tools, missing: vec![], login: None, claude_login: true, proxy_running: true, run: RunState::default() }
}

fn inputs() -> Inputs {
    Inputs { setup: None, stopped: None, cooldowns: vec![], fallbacks: vec![], disk: None, update: None, now: Utc::now() }
}

fn kinds(items: &[Item]) -> Vec<&str> {
    items.iter().map(|i| i.id.as_str()).collect()
}

#[test]
fn nothing_wrong_is_empty() {
    let mut i = inputs();
    i.setup = Some(setup(vec![tool("git", true, false), tool("claude", true, false), tool("cliproxy", false, true), tool("gh", false, true)]));
    i.disk = Some(crate::disk::Space { low: false, free: Some(10 << 30), min_free: 3 << 30 });
    assert!(build(&i).is_empty());
}

#[test]
fn setup_problems_and_order() {
    let mut s = setup(vec![tool("git", true, false), tool("claude", false, false), tool("cliproxy", true, true), tool("uv", false, true)]);
    s.proxy_running = false;
    s.login = Some("войдите".into());
    let mut i = inputs();
    i.setup = Some(s);
    i.update = Some(("v1.0.0".into(), "v1.1.0".into()));
    i.disk = Some(crate::disk::Space { low: true, free: Some(1 << 30), min_free: 3 << 30 });
    let items = build(&i);
    // Ошибки → предупреждения → сведения; необязательный uv — не проблема.
    assert_eq!(kinds(&items), ["tool:claude", "login", "cliproxy", "disk", "update"]);
    assert_eq!(items[0].level, Level::Error);
    assert_eq!(items[4].level, Level::Info);
    let json = serde_json::to_value(&items[0]).unwrap();
    assert_eq!(json["kind"], "toolMissing");
    assert_eq!(json["installable"], true);
}

#[test]
fn running_install_replaces_missing_tools() {
    let mut s = setup(vec![tool("claude", false, false)]);
    s.run = RunState { running: true, finished: false, ok: None, lines: vec!["скачиваю".into()] };
    let mut i = inputs();
    i.setup = Some(s);
    let items = build(&i);
    assert_eq!(kinds(&items), ["installing"]);
    assert_eq!(items[0].problem, Problem::Installing { last: Some("скачиваю".into()) });
}

#[test]
fn limits_from_stop_and_cooldowns() {
    let now = Utc::now();
    let future = (now + Duration::hours(2)).to_rfc3339();
    let past = (now - Duration::hours(1)).to_rfc3339();
    let mut i = inputs();
    i.now = now;
    i.stopped = Some(Stopped { until: Some(future.clone()), fallback: Some("gpt-5".into()) });
    i.cooldowns = vec![
        // Дубль остановки Claude — не второй пункт.
        ("claude".into(), Cooldown { until: future.clone(), reason: "лимит".into() }),
        ("model:gemini-pro".into(), Cooldown { until: future.clone(), reason: "429".into() }),
        ("cursor".into(), Cooldown { until: past, reason: "старое".into() }),
    ];
    i.fallbacks = vec![Fallback { preferred: Some("gemini-pro".into()), current: Some("grok-4".into()) }];
    let items = build(&i);
    assert_eq!(kinds(&items), ["limit:claude", "limit:model:gemini-pro"]);
    assert_eq!(items[0].problem, Problem::Limit { route: "claude".into(), until: Some(future.clone()), fallback: Some("gpt-5".into()), reason: None });
    assert_eq!(items[1].problem, Problem::Limit { route: "model:gemini-pro".into(), until: Some(future), fallback: Some("grok-4".into()), reason: Some("429".into()) });
}

// ---------- очистка ----------

fn redactor() -> Redactor {
    Redactor {
        home: Some("/home/alice".into()),
        users: vec!["alice".into()],
        paths: vec!["/srv/work/secret-crm".into(), "/home/alice/Vault".into()],
        names: vec!["Secret CRM".into(), "secret-crm".into(), "acme.example.org".into(), "web".into(), "ab".into()],
    }
}

#[test]
fn redacts_home_user_and_project_paths() {
    let r = redactor();
    let s = r.redact("open /home/alice/.config/slvs/x.json; repo /srv/work/secret-crm/src/main.rs; note /home/alice/Vault/a.md; by alice");
    assert_eq!(s, "open ~/.config/slvs/x.json; repo <project>/src/main.rs; note <project>/a.md; by <user>");
    // Windows: и с `\`, и с `\\` (JSON).
    let w = Redactor { home: Some(r"C:\Users\alice".into()), users: vec!["alice".into()], ..Default::default() };
    assert_eq!(w.redact(r"at C:\Users\alice\AppData and C:\\Users\\alice\\x"), r"at ~\AppData and ~\\x");
}

#[test]
fn redacts_project_names_as_words_only() {
    let r = redactor();
    assert_eq!(r.redact("task in Secret CRM and secret-crm, host acme.example.org"), "task in <project> and <project>, host <project>");
    // Общие и короткие названия не трогаются, части слов — тоже.
    assert_eq!(r.redact("web ab secret-crmx"), "web ab secret-crmx");
    assert_eq!(r.redact("~/.config/slvs/worktrees/myproj/myrepo/24b6-fix-login/src"), "~/.config/slvs/worktrees/<task>/src");
}

#[test]
fn redacts_tokens_of_all_kinds() {
    let r = Redactor::default();
    let cases = [
        ("key sk-ant-api03-AbCdEf0123456789xyz end", "key sk-*** end"),
        // Склеен из двух литералов: целиком похожий на токен текст не пускает в публичный снимок public_check.py.
        (concat!("ghp_", "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123"), "ghp_***"),
        ("github_pat_11ABCDEFG0123456789_abcdefXYZ", "github_pat_***"),
        ("glpat-AbCdEf0123456789xyz", "glpat-***"),
        ("Authorization: Bearer eyJhbGciOi.JIUzI1NiJ9.abc", "Authorization: ***"),
        ("curl -H 'Bearer abcdef123456'", "curl -H 'Bearer ***'"),
        ("bot 123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsawQ end", "bot <bot-token> end"),
        ("GET /x?access_token=abc123def&x=1", "GET /x?access_token=***&x=1"),
        (r#"{"apiKey": "zzzz-1234"}"#, r#"{"apiKey": "***"}"#),
        ("password=hunter22", "password=***"),
    ];
    for (input, want) in cases {
        assert_eq!(r.redact(input), want, "{input}");
    }
}

#[test]
fn redacts_emails_and_url_credentials() {
    let r = Redactor::default();
    assert_eq!(r.redact("from Jane.Doe+x@mail.example.com:"), "from <email>:");
    assert_eq!(r.redact("clone https://bob:s3cr3t@git.example.com/a.git"), "clone https://***@git.example.com/a.git");
    assert_eq!(r.redact("proxy socks5://u:p@1.2.3.4:1080 ok"), "proxy socks5://***@1.2.3.4:1080 ok");
    // Без учётных данных URL остаётся как был.
    assert_eq!(r.redact("see https://github.com/o/r/issues"), "see https://github.com/o/r/issues");
}

#[test]
fn redact_json_touches_only_strings() {
    let mut v = serde_json::json!({ "hint": "в /home/alice/bin", "n": 3, "list": ["alice"] });
    redactor().redact_json(&mut v);
    assert_eq!(v, serde_json::json!({ "hint": "в ~/bin", "n": 3, "list": ["<user>"] }));
}

#[test]
fn log_tail_keeps_last_lines_of_latest_day() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("desk-2026-12-09.log"), "old\n").unwrap();
    let text: String = (1..=300).map(|n| format!("line {n}\n")).collect();
    std::fs::write(dir.path().join("desk-2026-12-10.log"), &text).unwrap();
    std::fs::write(dir.path().join("update-1.log"), "other\n").unwrap();
    let p = latest_log(dir.path()).unwrap();
    assert!(p.ends_with("desk-2026-12-10.log"));
    let tail = read_tail(&p, LOG_LINES).unwrap();
    assert_eq!(tail.lines().count(), 200);
    assert!(tail.starts_with("line 101\n") && tail.ends_with("line 300"));
}
