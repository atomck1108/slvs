use super::*;

/// Импорт + запасной путь → `<id>-prod.json` (0600) и `<id>-prod.meta.json` (без секретов).
pub fn sync(paths: &McpPaths) -> McpStatus {
    let prev_meta: Meta = read_json(&paths.meta_file()).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let prev_config = read_json(&paths.config_file()).map(|v| servers_in(&v)).unwrap_or_default();
    let extra_names = prev_meta.extra.clone();
    let extra: HashSet<String> = extra_names.iter().cloned().collect();
    let search = paths.search_path();
    let mut config = Map::new();
    let mut infos: Vec<ServerInfo> = Vec::new();
    let (found, offered, sources) = scan(paths, &extra);
    for f in found {
        let (mut def, mut info) = harden(&f);
        prepare_stdio(&mut def, &search, &mut info);
        config.insert(f.name.clone(), def);
        infos.push(info);
    }
    // Импортированное раньше остаётся, даже если его уже убрали из общего конфига Claude.
    for m in prev_meta.servers.into_iter().filter(|m| m.origin == Origin::Imported) {
        if config.contains_key(&m.name) {
            continue;
        }
        if let Some((_, def)) = prev_config.iter().find(|(n, _)| *n == m.name) {
            config.insert(m.name.clone(), def.clone());
            infos.push(m);
        }
    }
    let mut kinds = Vec::new();
    let mut error = None;
    let env_file = paths.env_file();
    let needs_fallback = Kind::ALL.iter().any(|k| !infos.iter().any(|i| i.kind == *k));
    if needs_fallback && cfg!(unix) {
        if !env_file.exists() {
            if let Err(e) = write_private(&env_file, env_names(ENV_TEMPLATE)) {
                error = Some(format!("Не создать {}: {e}", env_file.display()));
            }
        }
        for (file, text, mode) in [(paths.wrapper(), WRAPPER, 0o700), (paths.dbhub_toml(), DBHUB_TOML, 0o600)] {
            if let Err(e) = write_private(&file, env_names(text)).and_then(|_| set_mode(&file, mode)) {
                error = Some(format!("Не записать {}: {e}", file.display()));
            }
        }
    }
    let filled = filled_vars(&env_file);
    for kind in Kind::ALL {
        let servers: Vec<ServerInfo> = infos.iter().filter(|i| i.kind == kind).cloned().collect();
        let mut ks = KindStatus {
            kind,
            label: kind.label().into(),
            state: KindState::Imported,
            message: String::new(),
            servers,
            missing: vec![],
            install: None,
        };
        if !ks.servers.is_empty() {
            let names: Vec<String> = ks.servers.iter().map(|s| format!("{} ({})", s.name, s.source)).collect();
            ks.message = format!("Импортирован: {}", names.join(", "));
        } else if !cfg!(unix) {
            ks.state = KindState::Unsupported;
            ks.message = format!("Не найден в настройках Claude; запасной путь ({}) — только Linux и macOS", tilde(paths, &env_file));
        } else {
            let missing: Vec<String> = required(kind).iter().map(|v| env_names(v)).filter(|v| !filled.contains(v)).collect();
            let program = fallback_program(kind, paths);
            if !missing.is_empty() {
                ks.state = KindState::NoCredentials;
                ks.message = format!("Не найден в настройках Claude. Нет учётных данных: заполните {} в {}", missing.join(", "), tilde(paths, &env_file));
                ks.missing = missing;
                if program.is_none() {
                    ks.install = Some(install_hint(kind, paths));
                }
            } else if let Some(program) = program {
                ks.state = KindState::Configured;
                ks.message = format!("Настроен из {}", tilde(paths, &env_file));
                let mut args = vec![env_file.to_string_lossy().into_owned(), kind.id().to_string()];
                args.extend(program);
                config.insert(kind.fallback_name(), json!({ "command": paths.wrapper().to_string_lossy(), "args": args }));
                ks.servers.push(fallback_info(kind, &env_file));
            } else {
                ks.state = KindState::NotInstalled;
                let hint = install_hint(kind, paths);
                ks.message = format!("Не установлено: команда {hint}");
                ks.install = Some(hint);
            }
        }
        kinds.push(ks);
    }
    let others: Vec<ServerInfo> = infos.iter().filter(|i| i.kind == Kind::Other).cloned().collect();
    if !others.is_empty() {
        let names: Vec<String> = others.iter().map(|s| format!("{} ({})", s.name, s.source)).collect();
        kinds.push(KindStatus {
            kind: Kind::Other,
            label: Kind::Other.label().into(),
            state: KindState::Imported,
            message: format!("Импортированы: {}", names.join(", ")),
            servers: others,
            missing: vec![],
            install: None,
        });
    }
    for def in config.values_mut() {
        ensure_path_env(def, &search);
    }
    let all: Vec<ServerInfo> = kinds.iter().flat_map(|k| k.servers.iter().cloned()).collect();
    let config_file = paths.config_file();
    let mut config_path = None;
    if config.is_empty() {
        let _ = std::fs::remove_file(&config_file);
    } else {
        let text = serde_json::to_string_pretty(&json!({ "mcpServers": config })).unwrap_or_default();
        let same = std::fs::read_to_string(&config_file).is_ok_and(|old| old == text);
        match if same { Ok(()) } else { write_private(&config_file, &text) } {
            Ok(()) => config_path = Some(config_file.to_string_lossy().into_owned()),
            Err(e) => error = Some(format!("Не записать {}: {e}", config_file.display())),
        }
    }
    let meta_text = serde_json::to_string_pretty(&Meta { servers: all.iter().filter(|s| s.origin == Origin::Imported).cloned().collect(), extra: extra_names })
        .unwrap_or_default();
    let same = std::fs::read_to_string(paths.meta_file()).is_ok_and(|old| old == meta_text);
    if let Err(e) = if same { Ok(()) } else { write_private(&paths.meta_file(), &meta_text) } {
        error = Some(format!("Не записать {}: {e}", paths.meta_file().display()));
    }
    let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
    tracing::info!("mcp прода: серверы {:?}", names);
    let mut st = McpStatus {
        config_file: config_path,
        env_file: env_file.to_string_lossy().into_owned(),
        kinds,
        global: vec![],
        error,
        offered,
        sources,
        login_shell: None,
    };
    mark_global(paths, &mut st);
    st
}
