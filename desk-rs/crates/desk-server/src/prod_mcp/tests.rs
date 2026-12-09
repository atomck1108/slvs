// Часть тестов — только Unix (скрипты sh, права файлов): на Windows их помощники не используются.
#![cfg_attr(not(unix), allow(dead_code))]

use super::*;

const SECRETS: [&str; 5] = ["ch-secret-pass", "pg-secret-pass", "glsa_secret_token", "env-ch-pass", "env-pg-pass"];

struct Fixture {
    tmp: tempfile::TempDir,
    paths: McpPaths,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repos = home.join("CodeProjects");
    std::fs::create_dir_all(repos.join("api")).unwrap();
    let paths = McpPaths {
        data_dir: home.join(".config/slvs"),
        home: home.clone(),
        claude_json: home.join(".claude.json"),
        desktop_configs: vec![home.join(".config/Claude/claude_desktop_config.json")],
        project_dirs: vec![repos.clone()],
        repos_root: Some(repos),
        path_dirs: vec![tmp.path().join("bin")],
        cursor_global: vec![home.join(".cursor/mcp.json")],
        vars: Vars::none(),
        prefix: "acme-prod".into(),
    };
    Fixture { tmp, paths }
}

fn write(path: &Path, v: &Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string_pretty(v).unwrap()).unwrap();
}

/// Общий конфиг владельца: ClickHouse и Grafana в общих mcpServers, Postgres — в этом проекте, плюс чужие серверы.
fn owner_claude_json(f: &Fixture) {
    let repo = f.paths.repos_root.as_ref().unwrap().join("api");
    write(
        &f.paths.claude_json,
        &json!({
            "numStartups": 12,
            "mcpServers": {
                "clickhouse": { "command": "uvx", "args": ["mcp-clickhouse"], "env": { "CLICKHOUSE_HOST": "ch.prod", "CLICKHOUSE_USER": "ro", "CLICKHOUSE_PASSWORD": "ch-secret-pass" } },
                "grafana": { "command": "docker", "args": ["run", "--rm", "-i", "-e", "GRAFANA_URL", "-e", "GRAFANA_SERVICE_ACCOUNT_TOKEN", "grafana/mcp-grafana", "-t", "stdio"],
                             "env": { "GRAFANA_URL": "https://g", "GRAFANA_SERVICE_ACCOUNT_TOKEN": "glsa_secret_token" } },
                "redmine": { "command": "redmine-mcp" },
                "github": { "type": "http", "url": "https://api.githubcopilot.com/mcp/" }
            },
            "projects": {
                repo.to_string_lossy(): { "mcpServers": {
                    "pg-prod": { "command": "uvx", "args": ["postgres-mcp"], "env": { "DATABASE_URI": "postgresql://ro:pg-secret-pass@db/prod" } }
                } },
                "/somewhere/else": { "mcpServers": { "pg-prod": { "command": "other" } } }
            }
        }),
    );
}

fn config_text(f: &Fixture) -> String {
    std::fs::read_to_string(f.paths.config_file()).unwrap()
}

fn kind(st: &McpStatus, k: Kind) -> &KindStatus {
    st.kinds.iter().find(|s| s.kind == k).unwrap()
}

#[test]
fn imports_user_and_project_scope_with_read_only_hardening() {
    let f = fixture();
    owner_claude_json(&f);
    let st = sync(&f.paths);
    assert!(st.error.is_none(), "{:?}", st.error);
    let cfg: Value = serde_json::from_str(&config_text(&f)).unwrap();
    let servers = cfg["mcpServers"].as_object().unwrap();
    let mut names: Vec<&String> = servers.keys().collect();
    names.sort();
    assert_eq!(names, ["clickhouse", "grafana", "pg-prod", "redmine"], "чужие серверы (github) не копируются, Redmine — сервер проекта");

    // Скопировано как есть, секреты — только в файле 0600.
    assert_eq!(servers["clickhouse"]["env"]["CLICKHOUSE_PASSWORD"], "ch-secret-pass");
    assert_eq!(servers["clickhouse"]["env"]["CLICKHOUSE_ALLOW_WRITE_ACCESS"], "false");
    assert_eq!(servers["clickhouse"]["env"]["CLICKHOUSE_MCP_QUERY_TIMEOUT"], "30");
    assert_eq!(servers["pg-prod"]["env"]["DATABASE_URI"], "postgresql://ro:pg-secret-pass@db/prod", "этот проект главнее чужого");
    assert_eq!(servers["pg-prod"]["args"], json!(["postgres-mcp", "--access-mode=restricted"]));
    assert_eq!(servers["grafana"]["args"].as_array().unwrap().last().unwrap(), "--disable-write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(f.paths.config_file()).unwrap().permissions().mode() & 0o777, 0o600);
    }

    let ch = kind(&st, Kind::Clickhouse);
    assert_eq!(ch.state, KindState::Imported);
    assert_eq!(ch.servers[0].source, "~/.claude.json (общий)");
    assert!(ch.servers[0].global);
    assert!(ch.servers[0].read_tools.contains(&"run_query".to_string()));
    let pg = kind(&st, Kind::Postgres);
    assert_eq!(pg.servers[0].flavor, "postgres-mcp");
    assert_eq!(pg.servers[0].added, vec!["--access-mode=restricted"]);
    assert!(pg.servers[0].source.contains("(проект ~/CodeProjects/api)"), "{}", pg.servers[0].source);
    assert!(!pg.servers[0].global);
    assert_eq!(st.global.len(), 3);
    let other = kind(&st, Kind::Other);
    assert_eq!(other.servers[0].flavor, "redmine");
    assert!(other.servers[0].read_tools.is_empty(), "инструменты неизвестных серверов спрашивают разрешение");

    // Всё, что уходит наружу (статус, метаданные), — без значений секретов.
    let public = serde_json::to_string(&st).unwrap() + &std::fs::read_to_string(f.paths.meta_file()).unwrap();
    for s in SECRETS {
        assert!(!public.contains(s), "секрет {s} в статусе или meta");
    }
    // Всё нашлось — запасной путь не нужен, env-файл не создаётся.
    assert!(!f.paths.env_file().exists());
}

#[test]
fn keeps_owner_settings_and_reads_desktop_and_mcp_json() {
    let f = fixture();
    write(
        &f.paths.claude_json,
        &json!({ "mcpServers": {
            "ch": { "command": "mcp-clickhouse", "env": { "CLICKHOUSE_HOST": "h", "CLICKHOUSE_ALLOW_WRITE_ACCESS": "true" } },
            "pg": { "command": "uvx", "args": ["postgres-mcp", "--access-mode", "unrestricted"] }
        } }),
    );
    write(&f.paths.desktop_configs[0], &json!({ "mcpServers": { "grafana": { "command": "/usr/bin/mcp-grafana", "args": ["--disable-write"] } } }));
    write(&f.paths.repos_root.as_ref().unwrap().join("api/.mcp.json"), &json!({ "mcpServers": { "grafana": { "command": "never-used" } } }));
    let st = sync(&f.paths);
    let cfg: Value = serde_json::from_str(&config_text(&f)).unwrap();
    assert_eq!(cfg["mcpServers"]["ch"]["env"]["CLICKHOUSE_ALLOW_WRITE_ACCESS"], "true", "настроенное владельцем не меняется");
    assert_eq!(cfg["mcpServers"]["pg"]["args"], json!(["postgres-mcp", "--access-mode", "unrestricted"]));
    let ch = &kind(&st, Kind::Clickhouse).servers[0];
    assert!(!ch.read_tools.contains(&"run_query".to_string()) && !ch.notes.is_empty());
    assert!(!kind(&st, Kind::Postgres).servers[0].read_tools.contains(&"execute_sql".to_string()));
    // .mcp.json репозитория проекта главнее Claude Desktop; --disable-write не дублируется.
    let g = &kind(&st, Kind::Grafana).servers[0];
    assert_eq!(g.flavor, "unknown");
    assert!(g.source.ends_with("api/.mcp.json"), "{}", g.source);

    std::fs::remove_file(f.paths.repos_root.as_ref().unwrap().join("api/.mcp.json")).unwrap();
    std::fs::remove_file(&f.paths.claude_json).unwrap();
    let st = sync(&f.paths);
    let g = &kind(&st, Kind::Grafana).servers[0];
    assert_eq!(g.source, "Claude Desktop");
    assert!(g.added.is_empty(), "флаг уже был");
    // Импортированное раньше остаётся, даже когда его нет в настройках Claude.
    assert_eq!(kind(&st, Kind::Clickhouse).servers[0].name, "ch");
}

#[test]
fn classify_by_command_url_and_env() {
    assert_eq!(classify("db", &json!({ "command": "npx", "args": ["@bytebase/dbhub", "--dsn", "postgres://x"] })), Some(Kind::Postgres));
    // DBHub под своим именем, DSN в env (как dbhub-prod из Cursor) — тоже Postgres.
    assert_eq!(classify("dbhub-prod", &json!({ "command": "/bin/node", "args": ["/home/u/dbhub/dist/index.js"], "env": { "DSN": "postgresql://u:p@h:5432/db" } })), Some(Kind::Postgres));
    assert_eq!(classify("dbhub-prod", &json!({ "command": "node", "args": ["dbhub.js", "--dsn=postgres://u@h/db"] })), Some(Kind::Postgres));
    assert_eq!(classify("dbhub-shop", &json!({ "command": "node", "args": ["dbhub.js"], "env": { "DSN": "mysql://u@h/db" } })), Some(Kind::Other));
    assert_eq!(classify("x", &json!({ "command": "run", "env": { "PGHOST": "h" } })), Some(Kind::Postgres));
    assert_eq!(classify("metrics", &json!({ "type": "http", "url": "https://grafana.example/mcp" })), Some(Kind::Grafana));
    assert_eq!(classify("analytics", &json!({ "command": "x", "env": { "CLICKHOUSE_HOST": "h" } })), Some(Kind::Clickhouse));
    assert_eq!(classify("pgadmin-docs", &json!({ "command": "x" })), None);
    assert_eq!(classify("redmine", &json!({ "command": "redmine-mcp" })), Some(Kind::Other));
    assert_eq!(classify("tracker", &json!({ "command": "npx", "args": ["-y", "@zereight/mcp-gitlab"] })), Some(Kind::Other));
    assert_eq!(classify("figma", &json!({ "command": "npx", "args": ["figma-developer-mcp"] })), None);
}

#[cfg(unix)]
#[test]
fn fallback_env_file_template_missing_and_configured() {
    let f = fixture();
    let st = sync(&f.paths);
    assert!(st.config_file.is_none(), "без серверов --mcp-config не передаётся");
    let env_text = std::fs::read_to_string(f.paths.env_file()).unwrap();
    assert!(env_text.contains(&env_names("PROD_CH_PASSWORD=")) && env_text.contains("GRAFANA_SERVICE_ACCOUNT_TOKEN="));
    for k in Kind::ALL {
        let ks = kind(&st, k);
        assert_eq!(ks.state, KindState::NoCredentials, "{k:?}");
        assert!(ks.install.is_some());
    }
    assert_eq!(kind(&st, Kind::Postgres).missing, vec![env_names("PROD_PG_DSN")]);

    // Владелец заполнил файл: шаблон больше не перезаписывается.
    std::fs::write(
        f.paths.env_file(),
        env_names("PROD_CH_HOST=ch\nPROD_CH_USER=ro\nPROD_CH_PASSWORD='env-ch-pass'\nPROD_PG_DSN=\"postgres://ro:env-pg-pass@db/p\"\nGRAFANA_URL=\n"),
    )
    .unwrap();
    // Программы: mcp-clickhouse в PATH, dbhub в DATA_DIR, mcp-grafana нет.
    let bin = f.tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("mcp-clickhouse"), "#!/bin/sh\n").unwrap();
    std::fs::create_dir_all(f.paths.dbhub_bin().parent().unwrap()).unwrap();
    std::fs::write(f.paths.dbhub_bin(), "").unwrap();
    let st = sync(&f.paths);
    assert!(std::fs::read_to_string(f.paths.env_file()).unwrap().contains("env-ch-pass"), "env-файл не перезаписан");
    assert_eq!(kind(&st, Kind::Clickhouse).state, KindState::Configured);
    assert_eq!(kind(&st, Kind::Postgres).state, KindState::Configured);
    let g = kind(&st, Kind::Grafana);
    assert_eq!(g.state, KindState::NoCredentials);
    assert_eq!(g.missing, vec!["GRAFANA_URL", "GRAFANA_SERVICE_ACCOUNT_TOKEN"]);

    let text = config_text(&f);
    for s in SECRETS {
        assert!(!text.contains(s), "секрет {s} в acme-prod.json");
    }
    let cfg: Value = serde_json::from_str(&text).unwrap();
    let ch = &cfg["mcpServers"][format!("{}-clickhouse", crate::ext::PROD_SERVER_PREFIX)];
    assert_eq!(ch["command"], f.paths.wrapper().to_string_lossy().as_ref());
    assert_eq!(ch["args"][1], "clickhouse");
    assert!(cfg["mcpServers"].get(format!("{}-grafana", crate::ext::PROD_SERVER_PREFIX)).is_none());
    assert!(std::fs::read_to_string(f.paths.dbhub_toml()).unwrap().contains("readonly = true"));

    // Grafana установлена, но учётных данных нет; потом наоборот — «не установлено».
    std::fs::write(f.paths.env_file(), "GRAFANA_URL=https://g\nGRAFANA_SERVICE_ACCOUNT_TOKEN=x\n").unwrap();
    let st = sync(&f.paths);
    assert_eq!(kind(&st, Kind::Grafana).state, KindState::NotInstalled);
    assert!(kind(&st, Kind::Grafana).message.starts_with("Не установлено: команда "));
}

#[cfg(unix)]
#[test]
fn wrapper_passes_secrets_only_through_env() {
    let f = fixture();
    sync(&f.paths);
    std::fs::write(f.paths.env_file(), env_names("PROD_CH_HOST=ch\nPROD_CH_USER=ro\nPROD_CH_PASSWORD='env ch $pass'\n")).unwrap();
    let out = desk_claude::command::std_command(f.paths.wrapper())
        .args([f.paths.env_file().to_str().unwrap(), "clickhouse", "sh", "-c", &env_names("echo \"$CLICKHOUSE_PASSWORD|$CLICKHOUSE_ALLOW_WRITE_ACCESS|${PROD_PG_DSN:-unset}\"")])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "env ch $pass|false|unset", "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn apply_adds_config_tools_and_prompt() {
    let f = fixture();
    owner_claude_json(&f);
    let mcp = ProdMcp::new(f.paths.clone());
    let mut setup = crate::claude_api::SessionSetup {
        cwd: "/w".into(),
        additional_directories: vec![],
        append: "Проект Acme.".into(),
        allowed_tools: vec![],
        disallowed_tools: vec![],
        trusted_roots: vec![],
        trust_doubtful: false,
        read_only_roots: vec![],
        git_merge: None,
        mcp_configs: vec![],
        effort: None,
        non_claude_disallowed_tools: vec![],
        env: vec![],
        settings: None,
        limits: None,
    };
    mcp.apply(&mut setup);
    assert_eq!(setup.mcp_configs, vec![f.paths.config_file().to_string_lossy().into_owned()]);
    for t in ["mcp__clickhouse__run_query", "mcp__clickhouse__list_tables", "mcp__pg-prod__execute_sql", "mcp__grafana__query_prometheus"] {
        assert!(setup.allowed_tools.contains(&t.to_string()), "{t}");
    }
    assert!(!setup.allowed_tools.iter().any(|t| t.ends_with("grafana_api_request") || t.contains("alerting_manage")));
    assert!(setup.append.contains("только чтение") && setup.append.contains("LIMIT"));
    let args = desk_claude::setup::CliArgs { mcp_configs: setup.mcp_configs.iter().map(PathBuf::from).collect(), ..Default::default() }.to_args();
    let joined = args.join(" ");
    for s in SECRETS {
        assert!(!joined.contains(s));
    }
}

#[test]
fn remove_global_with_backup() {
    let f = fixture();
    owner_claude_json(&f);
    let mcp = ProdMcp::new(f.paths.clone());
    let r = mcp.remove_global().unwrap();
    let mut removed = r.removed.clone();
    removed.sort();
    assert_eq!(removed, ["clickhouse", "grafana", "redmine"]);
    let backup: Value = serde_json::from_str(&std::fs::read_to_string(&r.backup).unwrap()).unwrap();
    assert!(backup["mcpServers"].get("clickhouse").is_some(), "копия — до правки");
    let now: Value = serde_json::from_str(&std::fs::read_to_string(&f.paths.claude_json).unwrap()).unwrap();
    assert!(now["mcpServers"].get("clickhouse").is_none() && now["mcpServers"].get("github").is_some());
    assert_eq!(now["numStartups"], 12, "остальное в ~/.claude.json не трогается");
    assert!(now["projects"].as_object().unwrap().len() == 2);
    assert!(r.status.global.is_empty());
    // Сервер остался у проекта и после нового импорта.
    let st = mcp.resync();
    assert_eq!(kind(&st, Kind::Clickhouse).servers[0].name, "clickhouse");
    assert!(config_text(&f).contains("ch-secret-pass"));
    assert!(mcp.remove_global().is_err(), "второй раз убирать нечего");
}

#[cfg(unix)]
fn exe(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

const CURSOR_SECRETS: [&str; 3] = ["glpat-cursor-secret", "sntrys_cursor_secret", "rk-cursor-secret"];

/// Cursor владельца: в репозитории проекта — GitLab (stdio, `${env:…}`) и Sentry (HTTP); в общем — ClickHouse,
/// Redmine и чужая Figma.
fn owner_cursor(f: &Fixture) {
    let repo = f.paths.repos_root.as_ref().unwrap().join("api");
    write(
        &repo.join(".cursor/mcp.json"),
        &json!({ "mcpServers": {
            "gitlab": { "command": "npx", "args": ["-y", "@zereight/mcp-gitlab"], "env": { "GITLAB_PERSONAL_ACCESS_TOKEN": "${env:GITLAB_TOKEN}", "GITLAB_API_URL": "https://gl.example/api/v4" } },
            "sentry": { "url": "https://sentry.example/mcp", "type": "streamable-http", "headers": { "Authorization": "Bearer sntrys_cursor_secret" } },
            "notes": { "command": "${workspaceFolder}/tools/notes-mcp", "disabled": true }
        } }),
    );
    write(
        &f.paths.cursor_global[0],
        &json!({ "mcpServers": {
            "clickhouse": { "command": "uvx", "args": ["mcp-clickhouse"], "env": { "CLICKHOUSE_HOST": "ch.cursor", "CLICKHOUSE_PASSWORD": "${env:CH_PASS}" }, "autoApprove": ["list_tables"] },
            "redmine": { "command": "uvx", "args": ["mcp-redmine"], "env": { "REDMINE_URL": "https://red.example", "REDMINE_API_KEY": "rk-cursor-secret" } },
            "figma": { "command": "npx", "args": ["figma-developer-mcp"] }
        } }),
    );
}

#[cfg(unix)]
#[test]
fn imports_cursor_workspace_and_global_with_paths_and_interpolation() {
    let mut f = fixture();
    owner_claude_json(&f);
    owner_cursor(&f);
    // Из меню KDE PATH урезан: npx и uvx есть только в PATH входной оболочки.
    let login_bin = f.tmp.path().join("login-bin");
    exe(&login_bin.join("npx"));
    exe(&login_bin.join("uvx"));
    f.paths.vars = Vars::fixed(
        [("GITLAB_TOKEN".to_string(), "glpat-cursor-secret".to_string())].into(),
        Some(format!("{}:/usr/bin", login_bin.display())),
    );
    let st = sync(&f.paths);
    let cfg: Value = serde_json::from_str(&config_text(&f)).unwrap();
    let servers = cfg["mcpServers"].as_object().unwrap();
    let mut names: Vec<&String> = servers.keys().collect();
    names.sort();
    assert_eq!(names, ["clickhouse", "gitlab", "grafana", "pg-prod", "redmine", "sentry"], "figma — только предложить, notes выключен");

    let gl = &servers["gitlab"];
    assert_eq!(gl["command"], login_bin.join("npx").to_string_lossy().as_ref(), "полный путь из PATH входной оболочки");
    assert_eq!(gl["env"]["GITLAB_PERSONAL_ACCESS_TOKEN"], "glpat-cursor-secret", "подстановка env раскрыта при импорте");
    assert!(gl["env"]["PATH"].as_str().unwrap().starts_with(&login_bin.to_string_lossy().into_owned()));
    assert_eq!(servers["sentry"], json!({ "type": "http", "url": "https://sentry.example/mcp", "headers": { "Authorization": "Bearer sntrys_cursor_secret" } }));
    // Cursor главнее Claude: ClickHouse из ~/.cursor/mcp.json, лишние ключи убраны, недостающая переменная — в заметке.
    let ch = &servers["clickhouse"];
    assert_eq!(ch["env"]["CLICKHOUSE_HOST"], "ch.cursor");
    assert_eq!(ch["env"]["CLICKHOUSE_PASSWORD"], "${CH_PASS}");
    assert!(ch.get("autoApprove").is_none());
    let chi = &kind(&st, Kind::Clickhouse).servers[0];
    assert_eq!(chi.source, "Cursor ~/.cursor/mcp.json");
    assert!(chi.notes.iter().any(|n| n.contains("CH_PASS")), "{:?}", chi.notes);
    assert_eq!(chi.command.as_deref(), Some(login_bin.join("uvx").to_string_lossy().as_ref()));

    let other = kind(&st, Kind::Other);
    let other_names: Vec<&str> = other.servers.iter().map(|s| s.name.as_str()).collect();
    assert!(other_names.contains(&"gitlab") && other_names.contains(&"sentry") && other_names.contains(&"redmine"), "{other_names:?}");
    assert_eq!(other.servers.iter().find(|s| s.name == "sentry").unwrap().transport, "http");
    assert_eq!(st.offered, vec![Offered { name: "figma".into(), source: "Cursor ~/.cursor/mcp.json".into(), transport: "stdio".into() }]);
    assert!(st.sources.iter().any(|s| s.ends_with("api/.cursor/mcp.json")));

    let public = serde_json::to_string(&st).unwrap() + &std::fs::read_to_string(f.paths.meta_file()).unwrap();
    for s in SECRETS.iter().chain(CURSOR_SECRETS.iter()) {
        assert!(!public.contains(s), "секрет {s} в статусе или meta");
    }
}

#[cfg(unix)]
#[test]
fn missing_program_is_reported() {
    let f = fixture();
    write(&f.paths.cursor_global[0], &json!({ "mcpServers": { "grafana": { "command": "mcp-grafana-nowhere" } } }));
    let st = sync(&f.paths);
    let g = &kind(&st, Kind::Grafana).servers[0];
    assert!(g.notes.iter().any(|n| n.contains("mcp-grafana-nowhere") && n.contains("не найдена")), "{:?}", g.notes);
}

#[test]
fn offered_server_can_be_imported_and_removed() {
    let f = fixture();
    owner_cursor(&f);
    let mcp = ProdMcp::new(f.paths.clone());
    assert!(mcp.status().offered.iter().any(|o| o.name == "figma"));
    let st = mcp.set_extra("figma", true).unwrap();
    assert!(st.offered.is_empty());
    assert!(kind(&st, Kind::Other).servers.iter().any(|s| s.name == "figma"));
    assert!(config_text(&f).contains("figma-developer-mcp"));
    let st = mcp.set_extra("figma", false).unwrap();
    assert!(st.offered.iter().any(|o| o.name == "figma"));
    assert!(!config_text(&f).contains("figma-developer-mcp"), "убранный не остаётся как «импортированный раньше»");
}

#[test]
fn reimports_when_source_file_changes() {
    let f = fixture();
    let mcp = ProdMcp::new(f.paths.clone());
    assert!(mcp.status().config_file.is_none());
    let file = f.paths.repos_root.as_ref().unwrap().join("api/.cursor/mcp.json");
    write(&file, &json!({ "mcpServers": { "gitlab": { "command": "/usr/bin/true" } } }));
    let st = mcp.status();
    assert!(kind(&st, Kind::Other).servers.iter().any(|s| s.name == "gitlab"), "новый файл Cursor подхвачен без кнопки");
    write(&file, &json!({ "mcpServers": { "gitlab": { "command": "/usr/bin/true", "args": ["--v2"] } } }));
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(later).unwrap();
    mcp.status();
    assert!(config_text(&f).contains("--v2"), "правка подхвачена по mtime");
}

#[test]
fn redmine_key_from_cursor_mcp_env() {
    let f = fixture();
    assert!(redmine_from_mcp(&f.paths).is_none());
    owner_cursor(&f);
    let r = redmine_from_mcp(&f.paths).unwrap();
    assert_eq!(r.key.as_ref().map(|k| k.0.as_str()), Some("rk-cursor-secret"));
    assert!(r.key.as_ref().unwrap().1.contains("«redmine»") && r.key.as_ref().unwrap().1.contains("Cursor"));
    assert_eq!(r.url.as_ref().map(|u| u.0.as_str()), Some("https://red.example"));
    // Нераскрытая подстановка — не ключ.
    write(&f.paths.cursor_global[0], &json!({ "mcpServers": { "redmine": { "command": "x", "args": ["--url", "red.example"], "env": { "REDMINE_API_KEY": "${env:RK}" } } } }));
    let r = redmine_from_mcp(&f.paths).unwrap();
    assert!(r.key.is_none());
    assert_eq!(r.url.unwrap().0, "https://red.example");
}
