use super::*;
use crate::types::{IssueStatus, Stage};
use std::collections::HashMap;

fn git_repo(root: &Path, name: &str) {
    std::fs::create_dir_all(root.join(name).join(".git")).unwrap();
}

fn hints() -> ProjectHints {
    let mut h = ProjectHints::default();
    h.vectors.insert("Billing".into(), vec!["client".into(), "server".into()]);
    h.vectors.insert("API".into(), vec!["server".into(), "docs".into()]);
    h.vectors.insert("Админка".into(), vec!["admin".into(), "server".into()]);
    h.keywords.insert("лендинг".into(), vec!["nextjs-client".into()]);
    h.keywords.insert("hh ".into(), vec!["hh-search".into()]);
    h
}

#[test]
fn config_lists_git_repos_from_hints() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repos");
    for r in ["client", "server", "docs", "admin", "nextjs-client"] {
        git_repo(&root, r);
    }
    // Папка без .git и игнорируемый репозиторий не попадают.
    std::fs::create_dir_all(root.join("hh-search")).unwrap();
    let root_s = root.to_string_lossy().into_owned();
    let cfg = from_config(&Value::Null, &root_s, &hints(), &["admin".into()], tmp.path());
    let names: Vec<&str> = cfg.repos.iter().map(|r| r.name.as_str()).collect();
    // BTreeMap векторов: API, Billing, Админка; потом ключевые слова.
    assert_eq!(names, vec!["server", "docs", "client", "nextjs-client"]);
    assert_eq!(cfg.repos[0].path, root.join("server").to_string_lossy());

    // Явный список: имена и пути.
    git_repo(tmp.path(), "elsewhere");
    let cfg = from_config(&json!({ "repos": ["client", "~/elsewhere", "missing"] }), &root_s, &hints(), &[], tmp.path());
    let names: Vec<&str> = cfg.repos.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, vec!["client", "elsewhere"]);
}

#[test]
fn config_from_full_desk_config() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    git_repo(&home.join("repos"), "client");
    git_repo(&home.join("repos"), "server");
    let env = crate::config::tests::fake_env(home);
    let merged = crate::config::merge_layers(&[json!({
        "reposRoot": "~/repos",
        "projectHints": { "vectors": { "Billing": ["client", "server"] } },
        "redmineBoard": { "agtx": { "enabled": true } },
        // Прежнее `board.engine: agtx` не действует: проект — со своей доской.
        "board": { "engine": "agtx" }
    })]);
    let cfg = crate::config::build_config(&merged, &env, home).unwrap();
    assert_eq!(cfg.redmine_board.repos.len(), 2, "репозитории — для импорта задач agtx");
    assert!(crate::board::native(&cfg, crate::projects::MAIN_PROJECT));
    let list = crate::projects::list_projects(&cfg, &HashMap::new());
    assert!(list[0].features.board);
    // Сессия проекта: строк и инструментов agtx нет.
    let s = crate::projects::claude_setup(&cfg, crate::projects::MAIN_PROJECT).unwrap();
    assert!(!s.allowed_tools.iter().any(|t| t.starts_with("mcp__agtx")) && !s.append.contains("agtx"), "{:?}", s.allowed_tools);
    // Правило: готовая задача — ссылка на создание MR владельцу.
    assert!(s.append.contains(crate::projects::MR_LINK_RULE));
}

fn task(id: &str, title: &str, status: &str) -> AgtxTask {
    AgtxTask { id: id.into(), title: title.into(), status: status.into(), deps_satisfied: true, ..Default::default() }
}

#[test]
fn redmine_id_from_title_or_description() {
    assert_eq!(redmine_of(&task("x", "#12345 Кнопка", "backlog")), Some(12345));
    let mut t = task("x", "Без номера #12", "backlog");
    assert_eq!(redmine_of(&t), None);
    t.description = Some("Задача Redmine #4242: https://r/issues/4242".into());
    assert_eq!(redmine_of(&t), Some(4242));
}

fn issue(id: i64, vectors: &[&str], project: &str, subject: &str) -> RedmineIssue {
    RedmineIssue {
        id,
        url: format!("https://r/issues/{id}"),
        subject: subject.into(),
        tracker: "Фича".into(),
        status: IssueStatus { id: 1, name: "В работе".into(), is_closed: false },
        stage: Stage::Dev,
        priority: "Нормальный".into(),
        project: project.into(),
        author: "A".into(),
        assigned_to: None,
        vectors: vectors.iter().map(|s| s.to_string()).collect(),
        created_on: "2026-01-01T00:00:00Z".into(),
        updated_on: "2026-01-02T00:00:00Z".into(),
        ext: Default::default(),
    }
}

#[test]
fn redmine_vector_picks_repo() {
    let all: Vec<String> = ["client", "server", "docs", "admin", "nextjs-client"].iter().map(|n| n.to_string()).collect();
    let h = hints();
    // Один репозиторий — выбран сразу.
    let c = pick_from(&issue(1, &[], "Acme", "Новый лендинг тарифов"), all.clone(), &h);
    assert_eq!((c.suggested.clone(), c.ambiguous), (vec!["nextjs-client".to_string()], false));
    // Вектор на несколько репозиториев — спросить.
    let c = pick_from(&issue(2, &["Billing"], "Acme", "Счета"), all.clone(), &h);
    assert_eq!(c.suggested, vec!["client", "server"]);
    assert!(c.ambiguous);
    assert_eq!(c.available.len(), 5);
    // Нет подсказок — спросить, выбор из всех.
    let c = pick_from(&issue(3, &["Неизвестный"], "Acme", "Что-то"), all, &h);
    assert!(c.suggested.is_empty() && c.ambiguous);
    // Репозиторий вне доски не предлагается.
    let c = pick_from(&issue(4, &["Админка"], "Acme", "Права"), vec!["server".into()], &h);
    assert_eq!((c.suggested.clone(), c.ambiguous), (vec!["server".to_string()], false));
}

#[test]
fn redmine_task_texts() {
    let i = issue(12345, &["Billing"], "Acme", "  Кнопка оплаты  ");
    assert_eq!(redmine_title(&i), "#12345 Кнопка оплаты");
    let d = RedmineIssueDetail { issue: i, description: "Сделать кнопку.".into(), journals: vec![], attachments: vec![] };
    let text = redmine_description(&d, None, &["/d/uploads/main/board/redmine-12345/1-shot.png".into()]);
    assert!(text.starts_with("Задача Redmine #12345: https://r/issues/12345\nФича, статус «В работе», приоритет Нормальный, вектор Billing."), "{text}");
    assert!(text.contains("\n\nСделать кнопку."));
    assert!(text.ends_with("Вложения:\n/d/uploads/main/board/redmine-12345/1-shot.png"), "{text}");
    // Карточка с таким описанием тоже узнаёт номер.
    let mut t = task("x", "Кнопка", "backlog");
    t.description = Some(text);
    assert_eq!(redmine_of(&t), Some(12345));
    assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
}
