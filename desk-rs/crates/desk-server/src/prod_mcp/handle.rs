use super::*;

// ---------- сервис ----------

/// Состояние MCP прода: синхронизируется при первом обращении и по кнопке «Импортировать из Cursor и Claude».
/// Отпечаток файлов-источников: путь и mtime.
pub(super) type Fingerprint = Vec<(PathBuf, Option<SystemTime>)>;

pub struct ProdMcp {
    paths: McpPaths,
    status: Mutex<Option<(McpStatus, Fingerprint)>>,
}

/// MCP прода у каждого проекта со своим `prodMcp: true`: свои файлы (`mcp/<id>-prod.json`),
/// свой импорт из настроек Cursor и Claude по папкам проекта.
pub struct ProdMcps {
    list: Vec<(String, ProdMcp)>,
    /// Общие пути (настройки Claude и Cursor, `PATH`) — для поиска программ и импорта в MCP проекта.
    base: McpPaths,
}

impl ProdMcps {
    pub fn new(config: &crate::config::DeskConfig, env: Arc<dyn crate::config::Env + Send + Sync>, data_dir: &Path) -> ProdMcps {
        let list = config
            .all_projects()
            .filter(|p| p.prod_mcp)
            .map(|p| (p.id.clone(), ProdMcp::new(McpPaths::for_project(p, env.clone(), data_dir))))
            .collect();
        ProdMcps { list, base: McpPaths::from_desk(config, env, data_dir) }
    }

    pub fn paths(&self) -> &McpPaths {
        &self.base
    }

    /// MCP прода проекта (`None` — у проекта он не включён).
    pub fn get(&self, pid: &str) -> Option<&ProdMcp> {
        self.list.iter().find(|(id, _)| id == pid).map(|(_, m)| m)
    }
}

impl ProdMcp {
    pub fn new(paths: McpPaths) -> ProdMcp {
        ProdMcp { paths, status: Mutex::new(None) }
    }

    pub fn paths(&self) -> &McpPaths {
        &self.paths
    }

    /// Текущее состояние; при первом вызове и после правки любого файла-источника (mtime) — синхронизация.
    pub fn status(&self) -> McpStatus {
        let fp = self.paths.fingerprint();
        let mut guard = self.status.lock().unwrap();
        let stale = guard.as_ref().is_none_or(|(_, old)| *old != fp);
        if stale {
            if guard.is_some() {
                tracing::info!("mcp прода: настройки поменялись — импорт заново");
            }
            let st = sync(&self.paths);
            // Синхронизация сама пишет файлы в DATA_DIR/mcp — отпечаток берём после неё.
            *guard = Some((st, self.paths.fingerprint()));
        }
        let mut st = guard.as_ref().map(|(s, _)| s.clone()).unwrap();
        mark_global(&self.paths, &mut st);
        st.login_shell = (self.paths.vars.login_info)();
        st
    }

    /// Импорт заново (кнопка): входная оболочка заново, настройки Cursor и Claude, `<id>-prod-mcp.env`.
    pub fn resync(&self) -> McpStatus {
        (self.paths.vars.refresh)();
        let mut st = sync(&self.paths);
        *self.status.lock().unwrap() = Some((st.clone(), self.paths.fingerprint()));
        st.login_shell = (self.paths.vars.login_info)();
        st
    }

    /// «Импортировать» сервер из общих настроек Cursor/Claude Desktop (или убрать выбранный раньше).
    pub fn set_extra(&self, name: &str, on: bool) -> anyhow::Result<McpStatus> {
        let mut meta: Meta = read_json(&self.paths.meta_file()).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        meta.extra.retain(|n| n != name);
        if on {
            meta.extra.push(name.to_string());
        } else {
            meta.servers.retain(|s| s.name != name);
        }
        write_private(&self.paths.meta_file(), &serde_json::to_string_pretty(&meta)?)?;
        Ok(self.resync())
    }

    /// Дополняет настройку сессии проекта: `--mcp-config`, чтение без карточки, строка в промпт.
    pub fn apply(&self, setup: &mut crate::claude_api::SessionSetup) {
        let st = self.status();
        let Some(file) = st.config_file.clone() else { return };
        let servers: Vec<&ServerInfo> = st.kinds.iter().flat_map(|k| k.servers.iter()).collect();
        if servers.is_empty() {
            return;
        }
        setup.mcp_configs.push(file);
        for s in &servers {
            let prefix = format!("mcp__{}__", tool_server_name(&s.name));
            setup.allowed_tools.extend(s.read_tools.iter().map(|t| format!("{prefix}{t}")));
        }
        let list: Vec<String> = servers.iter().map(|s| format!("{} ({})", s.name, s.kind.label())).collect();
        let line = format!(
            "MCP-серверы прода: {}. Это прод (базы, Grafana, трекеры), только чтение: ничего не меняй. Запросы держи дешёвыми — сначала схема, всегда LIMIT и узкий диапазон времени, без полных сканов больших таблиц.",
            list.join(", ")
        );
        setup.append = if setup.append.is_empty() { line } else { format!("{}\n{line}", setup.append) };
    }

    /// «Убрать из общего конфига Claude»: убирает наши серверы из общих `mcpServers` `~/.claude.json`
    /// (с копией рядом), чтобы они были только у проекта.
    pub fn remove_global(&self) -> anyhow::Result<RemoveGlobalResult> {
        let st = self.status();
        let ours: HashSet<String> = st.kinds.iter().flat_map(|k| k.servers.iter()).filter(|s| s.origin == Origin::Imported).map(|s| s.name.clone()).collect();
        let file = &self.paths.claude_json;
        let text = std::fs::read_to_string(file).map_err(|e| anyhow::anyhow!("Не прочитать {}: {e}", file.display()))?;
        let mut root: Value = serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("{} — не JSON: {e}", file.display()))?;
        let Some(servers) = root.get_mut("mcpServers").and_then(Value::as_object_mut) else {
            anyhow::bail!("В {} нет общих mcpServers", file.display())
        };
        let removed: Vec<String> = servers.keys().filter(|k| ours.contains(*k)).cloned().collect();
        if removed.is_empty() {
            anyhow::bail!("В общих mcpServers нет серверов проекта — убирать нечего");
        }
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let backup = PathBuf::from(format!("{}.bak-{stamp}", file.display()));
        std::fs::copy(file, &backup)?;
        set_mode(&backup, 0o600)?;
        for name in &removed {
            servers.remove(name);
        }
        write_private(file, &serde_json::to_string_pretty(&root)?)?;
        tracing::info!("mcp прода: из общего конфига Claude убраны {:?}, копия {}", removed, backup.display());
        Ok(RemoveGlobalResult { removed, backup: backup.display().to_string(), status: self.status() })
    }
}

/// Имя сервера в именах инструментов Claude Code (`mcp__<имя>__<инструмент>`).
pub(super) fn tool_server_name(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}

pub(super) fn mark_global(paths: &McpPaths, st: &mut McpStatus) {
    let global = global_names(paths);
    let mut names = Vec::new();
    for k in &mut st.kinds {
        for s in &mut k.servers {
            s.global = s.origin == Origin::Imported && global.contains(&s.name);
            if s.global {
                names.push(s.name.clone());
            }
        }
    }
    st.global = names;
}

#[derive(Serialize, Deserialize, Default)]
pub(super) struct Meta {
    pub(super) servers: Vec<ServerInfo>,
    /// Выбранные кнопкой «Импортировать» серверы из общих настроек Cursor/Claude Desktop.
    #[serde(default)]
    pub(super) extra: Vec<String>,
}
