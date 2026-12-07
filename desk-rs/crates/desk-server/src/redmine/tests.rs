use std::path::PathBuf;

use super::model::{describe_change, RawDetail};
use super::*;
use crate::types::Stage;
use crate::env_resolve::ResolvedEnv;
use desk_claude::shell_env::LoginEnv;

struct Case {
    _tmp: tempfile::TempDir,
    input: SettingsInput,
}

/// keys.env, «процесс», снимок входной оболочки и Cursor с MCP-сервером Redmine.
fn case(keys: &str, process: &[(&str, &str)], login: &[(&str, &str)], config_key: Option<&str>, cursor_redmine: bool) -> Case {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".config/slvs");
    std::fs::create_dir_all(&data).unwrap();
    let keys_file = data.join("keys.env");
    std::fs::write(&keys_file, keys).unwrap();
    if cursor_redmine {
        std::fs::create_dir_all(home.join(".cursor")).unwrap();
        std::fs::write(
            home.join(".cursor/mcp.json"),
            r#"{"mcpServers": {"redmine": {"command": "uvx", "args": ["mcp-redmine"], "env": {"REDMINE_URL": "https://mcp-red.example", "REDMINE_API_KEY": "k-mcp"}}}}"#,
        )
        .unwrap();
    }
    let p: HashMap<String, String> = process.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let l: HashMap<String, String> = login.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let env: Arc<dyn Env + Send + Sync> = Arc::new(HomeEnv { inner: ResolvedEnv::with(Some(keys_file), Arc::new(LoginEnv::fixed(l)), Box::new(move |k| p.get(k).cloned())), home: home.clone() });
    let mcp = crate::prod_mcp::McpPaths {
        data_dir: data.clone(),
        home: home.clone(),
        claude_json: home.join(".claude.json"),
        desktop_configs: vec![],
        project_dirs: vec![],
        repos_root: None,
        path_dirs: vec![],
        cursor_global: vec![home.join(".cursor/mcp.json")],
        vars: crate::prod_mcp::Vars::none(),
        prefix: "bothub".into(),
    };
    let input = SettingsInput {
        config_url: DEFAULT_URL.into(),
        config_key: config_key.map(String::from).into(),
        config_file: data.join("desk.config.json"),
        env_fallback: true,
        env,
        mcp: Some(mcp),
        adopt: None,
    };
    Case { _tmp: tmp, input }
}

/// ResolvedEnv с домашней папкой теста.
struct HomeEnv {
    inner: ResolvedEnv,
    home: PathBuf,
}

impl Env for HomeEnv {
    fn var(&self, name: &str) -> Option<String> {
        self.inner.var(name)
    }
    fn home(&self) -> PathBuf {
        self.home.clone()
    }
    fn var_wait(&self, name: &str) -> Option<String> {
        self.inner.var_wait(name)
    }
    fn origin(&self, name: &str) -> Option<String> {
        self.inner.origin(name).map(|o| o.replace(&self.home.display().to_string(), "~"))
    }
    fn keys_file(&self) -> Option<PathBuf> {
        self.inner.keys_file()
    }
}

#[test]
fn key_source_order() {
    let all_login = [("REDMINE_API_KEY", "k-login")];
    // 1. desk.config.json
    let c = case("REDMINE_API_KEY=k-file\n", &[("REDMINE_API_KEY", "k-proc")], &all_login, Some(" k-config "), true);
    let s = resolve_settings(&c.input);
    assert_eq!((s.key.as_deref(), s.key_source.as_deref()), (Some("k-config"), Some("~/.config/slvs/desk.config.json (redmineApiKey)")));
    // 2. keys.env
    let c = case("REDMINE_API_KEY='k-file'\n", &[("REDMINE_API_KEY", "k-proc")], &all_login, None, true);
    let s = resolve_settings(&c.input);
    assert_eq!(s.key.as_deref(), Some("k-file"));
    assert!(s.key_source.unwrap().ends_with("keys.env"));
    // 3. процесс
    let c = case("# REDMINE_API_KEY=\n", &[("REDMINE_API_KEY", "k-proc")], &all_login, None, true);
    assert_eq!(resolve_settings(&c.input).key_source.as_deref(), Some("окружение процесса"));
    // 4. входная оболочка (из меню KDE .zshrc в процессе нет)
    let c = case("", &[], &[("REDMINE_API_KEY", "k-login"), ("REDMINE_URL", "https://login-red.example/")], None, true);
    let s = resolve_settings(&c.input);
    assert_eq!((s.key.as_deref(), s.key_source.as_deref()), (Some("k-login"), Some("входная оболочка (~/.zshrc)")));
    assert_eq!(s.url, "https://login-red.example");
    // 5. MCP-сервер Redmine из Cursor — и адрес оттуда же.
    let c = case("", &[], &[], None, true);
    let s = resolve_settings(&c.input);
    assert_eq!(s.key.as_deref(), Some("k-mcp"));
    assert!(s.key_source.as_deref().unwrap().contains("«redmine»"));
    assert_eq!(s.url, "https://mcp-red.example");
    // Нигде нет: ключа нет, адрес по умолчанию, в статусе — ни одного значения.
    let c = case("", &[], &[], None, false);
    let s = resolve_settings(&c.input);
    assert!(s.key.is_none());
    assert_eq!((s.url.as_str(), s.url_source.as_str()), (DEFAULT_URL, "настройки проекта (Redmine)"));
    assert!(no_key_message(&s.searched).contains("keys.env"));
}

#[test]
fn settings_json_has_no_key_value() {
    let c = case("REDMINE_API_KEY=k-secret-value\n", &[], &[], None, false);
    let s = resolve_settings(&c.input);
    let text = serde_json::to_string(&s).unwrap();
    assert!(!text.contains("k-secret-value"), "{text}");
    assert!(text.contains("keySource"));
}

#[tokio::test]
async fn check_reports_missing_key_and_401() {
    let c = case("", &[], &[], None, false);
    let r = Redmine::with_input(c.input.clone());
    let res = r.check().await;
    assert_eq!(res.problem.as_deref(), Some("no_key"));
    assert!(res.message.contains("REDMINE_API_KEY"));
    // Ключ есть, а адреса нет (по умолчанию он не задан) — просьба вписать адрес, без запроса.
    let c = case("REDMINE_API_KEY=k\n", &[], &[], None, false);
    let res = Redmine::with_input(c.input.clone()).check().await;
    assert_eq!((res.problem.as_deref(), res.message.as_str()), (Some("http"), NO_URL));

    // Redmine отвечает 401 на любой запрос.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let _ = sock.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        }
    });
    let c = case(&format!("REDMINE_API_KEY=k-bad-secret\nREDMINE_URL=http://{addr}\n"), &[], &[], None, false);
    let r = Redmine::with_input(c.input.clone());
    let res = r.check().await;
    assert!(!res.ok);
    assert_eq!(res.problem.as_deref(), Some("unauthorized"), "{}", res.message);
    assert!(res.message.contains("401") && !res.message.contains("k-bad-secret"));
    assert!(res.key_source.unwrap().ends_with("keys.env"));
}

/// Ключа не было (входная оболочка не успела, `keys.env` дописали позже): через `RETRY_NO_KEY`
/// поиск повторяется сам, без «Обновить» и перезапуска; найденный ключ не ищется заново.
#[tokio::test]
async fn key_searched_only_on_check_and_adopted_into_settings() {
    let mut c = case("", &[], &[], None, false);
    let data = tempfile::tempdir().unwrap();
    c.input.adopt = Some((data.path().to_path_buf(), "bothub".into()));
    let r = Redmine::with_input(c.input.clone());
    assert!(r.settings().await.key.is_none());
    let keys = c.input.env.keys_file().unwrap();
    std::fs::write(&keys, "REDMINE_API_KEY=k-later\n").unwrap();
    assert!(r.settings().await.key.is_none(), "по таймеру не ищет — только «Проверить»");
    r.reload_settings();
    assert_eq!(r.settings().await.key.as_deref(), Some("k-later"));
    let secrets = crate::project_store::read_secrets(data.path());
    assert_eq!(secrets["bothub"]["redmineApiKey"], "k-later", "ключ перенесён в настройки проекта");
    std::fs::write(&keys, "REDMINE_API_KEY=k-other\n").unwrap();
    r.reload_settings();
    assert_eq!(r.settings().await.key.as_deref(), Some("k-later"), "дальше ключ — из настроек проекта");
}

#[test]
fn stages() {
    assert_eq!(stage_of_status("Новая", false), Stage::New);
    assert_eq!(stage_of_status("Ожидает код-ревью", false), Stage::Review);
    assert_eq!(stage_of_status("Что-то", false), Stage::Dev);
    assert_eq!(stage_of_status("Новая", true), Stage::Done);
}

#[test]
fn change_descriptions() {
    let statuses: HashMap<String, String> = [("1".into(), "Новая".into()), ("2".into(), "В работе".into())].into();
    let d = RawDetail { property: "attr".into(), name: "status_id".into(), old_value: Some("1".into()), new_value: Some("2".into()) };
    assert_eq!(describe_change(&d, &statuses, &HashMap::new()), "Статус: Новая → В работе");
    let cf = RawDetail { property: "cf".into(), name: "5".into(), old_value: None, new_value: Some("x".into()) };
    let fields: HashMap<String, String> = [("5".into(), "Вектор".into())].into();
    assert_eq!(describe_change(&cf, &statuses, &fields), "Вектор: + x");
}
