use super::*;

// ---------- «только чтение» ----------

const CH_LIST: &[&str] = &["list_databases", "list_tables"];
const PG_CRYSTAL_READ: &[&str] = &[
    "list_schemas",
    "list_objects",
    "get_object_details",
    "explain_query",
    "analyze_workload_indexes",
    "analyze_query_indexes",
    "analyze_db_health",
    "get_top_queries",
];
/// mcp-grafana v1.6.3 с `--disable-write` (`tools/list`): чтение. Без `grafana_api_request`, `alerting_manage_*`.
pub(super) const GRAFANA_READ: &[&str] = &[
    "analyze_loki_labels",
    "check_datasources_health",
    "diff_tempo_traces",
    "generate_deeplink",
    "get_alert_group",
    "get_annotation_tags",
    "get_annotations",
    "get_assertions",
    "get_current_oncall_users",
    "get_dashboard_by_uid",
    "get_dashboard_panel_queries",
    "get_dashboard_property",
    "get_dashboard_summary",
    "get_datasource",
    "get_doc",
    "get_incident",
    "get_oncall_shift",
    "get_panel_image",
    "get_plugin",
    "get_sift_analysis",
    "get_sift_investigation",
    "get_snapshot",
    "get_tempo_trace",
    "get_tempo_traceql_docs",
    "list_alert_groups",
    "list_dashboard_versions",
    "list_datasources",
    "list_incident_custom_fields",
    "list_incidents",
    "list_loki_label_names",
    "list_loki_label_values",
    "list_oncall_schedules",
    "list_oncall_teams",
    "list_oncall_users",
    "list_prometheus_label_names",
    "list_prometheus_label_values",
    "list_prometheus_metric_metadata",
    "list_prometheus_metric_names",
    "list_provisioning_repositories",
    "list_pyroscope_label_names",
    "list_pyroscope_label_values",
    "list_pyroscope_profile_types",
    "list_sift_investigations",
    "list_snapshots",
    "list_tempo_attribute_names",
    "list_tempo_attribute_values",
    "query_loki_logs",
    "query_loki_patterns",
    "query_loki_stats",
    "query_prometheus",
    "query_prometheus_histogram",
    "query_pyroscope",
    "query_tempo_metrics",
    "search_dashboards",
    "search_docs",
    "search_folders",
    "search_plugin_information",
    "search_tempo_traces",
    "user_info",
];

pub(super) fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

pub(super) fn args_of(def: &Value) -> Vec<String> {
    def.get("args").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default()
}

fn push_arg(def: &mut Value, arg: &str) {
    let obj = def.as_object_mut().expect("определение — объект");
    let args = obj.entry("args").or_insert_with(|| Value::Array(vec![]));
    if let Some(a) = args.as_array_mut() {
        a.push(Value::String(arg.into()));
    }
}

fn is_container(def: &Value) -> bool {
    let cmd = def.get("command").and_then(Value::as_str).unwrap_or_default();
    let base = Path::new(cmd).file_name().and_then(|s| s.to_str()).unwrap_or_default();
    matches!(base, "docker" | "podman") && args_of(def).iter().any(|a| a == "run")
}

/// Переменная окружения сервера (несекретная), если её ещё нет. Для `docker run` — ещё `-e ИМЯ=значение`.
fn ensure_env(def: &mut Value, name: &str, value: &str, added: &mut Vec<String>) {
    let has_env = def.get("env").and_then(Value::as_object).is_some_and(|m| m.contains_key(name));
    let in_args = args_of(def).iter().any(|a| a == name || a.starts_with(&format!("{name}=")));
    if has_env || in_args {
        return;
    }
    if is_container(def) {
        let args = def.get_mut("args").and_then(Value::as_array_mut).expect("docker run с args");
        let at = args.iter().position(|a| a.as_str() == Some("run")).map(|i| i + 1).unwrap_or(0);
        args.insert(at, Value::String(format!("{name}={value}")));
        args.insert(at, Value::String("-e".into()));
    } else {
        let obj = def.as_object_mut().expect("определение — объект");
        let env = obj.entry("env").or_insert_with(|| Value::Object(Map::new()));
        if let Some(m) = env.as_object_mut() {
            m.insert(name.into(), Value::String(value.into()));
        }
    }
    added.push(format!("{name}={value}"));
}

fn env_value(def: &Value, name: &str) -> Option<String> {
    if let Some(v) = def.get("env").and_then(|e| e.get(name)).and_then(Value::as_str) {
        return Some(v.to_string());
    }
    args_of(def).iter().find_map(|a| a.strip_prefix(&format!("{name}=")).map(String::from))
}

/// Включает «только чтение», где сервер это умеет; возвращает описание сервера.
pub(super) fn harden(f: &Found) -> (Value, ServerInfo) {
    let mut def = f.def.clone();
    let hay = haystack(&f.name, &def);
    let stdio = def.get("command").is_some();
    let mut added = Vec::new();
    let mut notes = Vec::new();
    let mut read = Vec::new();
    let flavor: &str;
    match f.kind {
        Kind::Clickhouse => {
            if hay.contains("mcp-clickhouse") || hay.contains("mcp_clickhouse") || hay.contains("mcp/clickhouse") {
                flavor = "mcp-clickhouse";
                read.extend(strings(CH_LIST));
                if stdio {
                    ensure_env(&mut def, "CLICKHOUSE_ALLOW_WRITE_ACCESS", "false", &mut added);
                    ensure_env(&mut def, "CLICKHOUSE_MCP_QUERY_TIMEOUT", QUERY_TIMEOUT_SECS, &mut added);
                }
                let write = env_value(&def, "CLICKHOUSE_ALLOW_WRITE_ACCESS").is_some_and(|v| v.eq_ignore_ascii_case("true"));
                if write {
                    notes.push("В исходном конфиге включена запись (CLICKHOUSE_ALLOW_WRITE_ACCESS=true) — не менял; run_query спрашивает разрешения.".into());
                } else if stdio {
                    read.push("run_query".into());
                } else {
                    notes.push("HTTP-сервер: режим только чтения задаётся на его стороне.".into());
                }
            } else {
                flavor = "unknown";
                notes.push("Неизвестный сервер ClickHouse: только чтение не проверить — нужен read-only пользователь.".into());
            }
        }
        Kind::Postgres => {
            if hay.contains("postgres-mcp") || hay.contains("postgres_mcp") || hay.contains("crystaldba") {
                flavor = "postgres-mcp";
                read.extend(strings(PG_CRYSTAL_READ));
                let args = args_of(&def);
                let mode = args.iter().enumerate().find_map(|(i, a)| {
                    a.strip_prefix("--access-mode=").map(String::from).or_else(|| (a == "--access-mode").then(|| args.get(i + 1).cloned().unwrap_or_default()))
                });
                match mode.as_deref() {
                    None if stdio => {
                        push_arg(&mut def, "--access-mode=restricted");
                        added.push("--access-mode=restricted".into());
                        read.push("execute_sql".into());
                    }
                    Some("restricted") => read.push("execute_sql".into()),
                    Some(other) => notes.push(format!("В исходном конфиге --access-mode={other} — не менял; execute_sql спрашивает разрешения.")),
                    None => notes.push("HTTP-сервер: режим restricted задаётся на его стороне.".into()),
                }
            } else if hay.contains("dbhub") {
                flavor = "dbhub";
                read.extend(strings(&["search_objects", "explain_sql"]));
                notes.push("DBHub: только чтение задаётся в его dbhub.toml (readonly = true у execute_sql); execute_sql спрашивает разрешения.".into());
            } else if hay.contains("server-postgres") {
                flavor = "server-postgres";
                notes.push("Архивный эталонный сервер: «READ ONLY» у него обходится — нужен read-only пользователь БД; query спрашивает разрешения.".into());
            } else {
                flavor = "unknown";
                notes.push("Неизвестный сервер Postgres: только чтение не проверить — нужен read-only пользователь.".into());
            }
        }
        Kind::Grafana => {
            flavor = if hay.contains("mcp-grafana") || hay.contains("mcp/grafana") || !stdio { "mcp-grafana" } else { "unknown" };
            if flavor == "mcp-grafana" {
                read.extend(strings(GRAFANA_READ));
            }
            if stdio && flavor == "mcp-grafana" {
                if !args_of(&def).iter().any(|a| a == "--disable-write" || a == "-disable-write" || a.starts_with("--disable-write=")) {
                    push_arg(&mut def, "--disable-write");
                    added.push("--disable-write".into());
                }
            } else if !stdio {
                notes.push("HTTP-сервер: --disable-write задаётся на его стороне.".into());
            } else {
                notes.push("Неизвестный сервер Grafana: запись не отключить — нужен сервис-аккаунт с ролью Viewer.".into());
            }
        }
        Kind::Other => {
            flavor = other_flavor(&f.name, &def).unwrap_or("other");
            notes.push("Только чтение не проверить: все инструменты спрашивают разрешение.".into());
        }
    }
    notes.extend(f.notes.iter().cloned());
    let info = ServerInfo {
        name: f.name.clone(),
        kind: f.kind,
        origin: Origin::Imported,
        source: f.source.clone(),
        flavor: flavor.into(),
        added,
        notes,
        read_tools: read,
        global: false,
        transport: transport_of(&def),
        command: None,
    };
    (def, info)
}

/// stdio-сервер: команда — полный путь (из меню KDE в `PATH` нет `~/.local/bin`, nvm и т.п.), в `env` — `PATH`.
pub(super) fn prepare_stdio(def: &mut Value, search: &[String], info: &mut ServerInfo) {
    let Some(cmd) = def.get("command").and_then(Value::as_str).map(String::from) else { return };
    match desk_claude::shell_env::which_in(&cmd, search) {
        Some(full) => {
            let full = full.to_string_lossy().into_owned();
            def["command"] = Value::String(full.clone());
            info.command = Some(full);
        }
        None => {
            info.command = Some(cmd.clone());
            info.notes.push(format!(
                "Программа {cmd} не найдена ни в PATH входной оболочки, ни в ~/.local/bin, ~/.cargo/bin, ~/go/bin, nvm — сервер не запустится. Установите её или укажите полный путь в настройках Cursor/Claude."
            ));
        }
    }
    ensure_path_env(def, search);
}

/// `PATH` для stdio-сервера: npx/uvx и скрипты `#!/usr/bin/env node` ищут программы в нём. Свой `PATH` владельца не трогаем.
pub(super) fn ensure_path_env(def: &mut Value, search: &[String]) {
    if def.get("command").is_none() || search.is_empty() {
        return;
    }
    let mut dirs: Vec<String> = Vec::new();
    if let Some(dir) = def.get("command").and_then(Value::as_str).and_then(|c| Path::new(c).parent()).map(|d| d.to_string_lossy().into_owned()) {
        if !dir.is_empty() {
            dirs.push(dir);
        }
    }
    for d in search {
        if !dirs.contains(d) {
            dirs.push(d.clone());
        }
    }
    let obj = def.as_object_mut().expect("определение — объект");
    let env = obj.entry("env").or_insert_with(|| Value::Object(Map::new()));
    if let Some(m) = env.as_object_mut() {
        if !m.keys().any(|k| k == "PATH") {
            m.insert("PATH".into(), Value::String(dirs.join(&desk_claude::command::PATH_SEP.to_string())));
        }
    }
}
