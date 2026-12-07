//! Подключение к сессиям: `--mcp-config`, подстановка переменных, виды серверов и список проекта.

use super::*;

impl ProjectMcp {
    /// Определение с подставленными переменными; `Err` — каких не хватает.
    pub fn resolved(&self, pid: &str, name: &str) -> anyhow::Result<Result<Value, Vec<String>>> {
        let s = self.load(pid);
        let def = s.servers.get(name).ok_or_else(|| anyhow!("Сервера {name} нет в MCP проекта"))?;
        Ok(self.resolve(def, &self.load_meta(pid).servers.get(name).map(|m| m.required_env.clone()).unwrap_or_default()))
    }

    fn resolve(&self, def: &Value, required: &[String]) -> Result<Value, Vec<String>> {
        let mut missing = self.missing(required);
        let lookup = |k: &str| self.lookup(k);
        let ctx = cursor::Ctx { home: &self.home, workspace: None, lookup: &lookup };
        let mut d = def.clone();
        map_strings(&mut d, &mut |s| cursor::interpolate(s, &ctx, &mut missing));
        missing.sort();
        missing.dedup();
        if missing.is_empty() {
            Ok(d)
        } else {
            Err(missing)
        }
    }

    /// `<id>.run.json` для сессий проекта: серверы с подставленными переменными (без нехватающих).
    pub fn run_config(&self, pid: &str) -> anyhow::Result<Option<RunConfig>> {
        let s = self.load(pid);
        let meta = self.load_meta(pid);
        let file = self.run_file(pid);
        let mut servers = Map::new();
        let mut names = Vec::new();
        let mut allowed = Vec::new();
        let mut skipped = Vec::new();
        for (name, def) in &s.servers {
            let m = meta.servers.get(name).cloned().unwrap_or_default();
            match self.resolve(def, &m.required_env) {
                Ok(d) => {
                    servers.insert(name.clone(), d);
                    names.push(name.clone());
                    let prefix = crate::prod_mcp::tool_prefix(name);
                    for t in m.readonly_tools.iter().chain(m.flavor_tools.iter()) {
                        let full = format!("{prefix}{t}");
                        if !allowed.contains(&full) {
                            allowed.push(full);
                        }
                    }
                }
                Err(missing) => skipped.push((name.clone(), missing)),
            }
        }
        if servers.is_empty() {
            let _ = std::fs::remove_file(&file);
            return Ok(None);
        }
        let text = serde_json::to_string_pretty(&json!({ "mcpServers": servers }))?;
        if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
            write_private(&file, &text)?;
        }
        Ok(Some(RunConfig { file: file.to_string_lossy().into_owned(), servers: names, allowed, skipped }))
    }

    /// Дополняет настройку сессии проекта: `--mcp-config`, «только чтение» без карточки, строка в промпт.
    pub fn apply(&self, pid: &str, setup: &mut crate::claude_api::SessionSetup) {
        let run = match self.run_config(pid) {
            Ok(Some(r)) => r,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!("mcp проекта {pid}: {e:#}");
                return;
            }
        };
        for (name, missing) in &run.skipped {
            tracing::info!("mcp проекта {pid}: {name} не подключён — нет переменных {missing:?}");
        }
        if !setup.mcp_configs.contains(&run.file) {
            setup.mcp_configs.push(run.file.clone());
        }
        for t in &run.allowed {
            if !setup.allowed_tools.contains(t) {
                setup.allowed_tools.push(t.clone());
            }
        }
        let line = format!(
            "MCP проекта: {} (инструменты mcp__<сервер>__…). Инструменты, которые владелец не отметил «только чтение», спрашивают разрешение.",
            run.servers.join(", ")
        );
        setup.append = if setup.append.is_empty() { line } else { format!("{}\n{line}", setup.append) };
    }

    fn view(&self, name: &str, def: &Value, m: &ServerMeta) -> ServerView {
        let masked = mask_def(def);
        let missing = self.missing(&m.required_env);
        let probe = m.probe.clone();
        let status = if !missing.is_empty() {
            "needs_env"
        } else {
            match &probe {
                Some(p) if p.ok => "ok",
                Some(_) => "error",
                None => "unknown",
            }
        };
        let mut readonly = m.readonly_tools.clone();
        readonly.extend(m.flavor_tools.iter().filter(|t| !m.readonly_tools.contains(t)).cloned());
        ServerView {
            name: name.into(),
            transport: if def.get("command").is_some() { "stdio".into() } else { def.get("type").and_then(Value::as_str).unwrap_or("http").into() },
            command: def.get("command").and_then(Value::as_str).map(String::from),
            args: str_list(masked.get("args")),
            url: masked.get("url").and_then(Value::as_str).map(String::from),
            env: vars_of(def.get("env")),
            headers: vars_of(def.get("headers")),
            status: status.into(),
            missing_env: missing,
            required_env: m.required_env.clone(),
            tools: probe.as_ref().and_then(|p| p.tools),
            tool_names: probe.as_ref().map(|p| p.tool_names.clone()).unwrap_or_default(),
            probe_error: probe.as_ref().and_then(|p| p.error.clone()),
            probe_stderr: probe.as_ref().and_then(|p| p.stderr.clone()),
            probed_at: probe.as_ref().map(|p| p.at.clone()),
            readonly_tools: readonly,
            proposed_readonly: m.proposed_readonly.clone(),
            added: m.added.clone(),
            note: m.note.clone(),
            source: m.source.clone(),
            added_by: m.added_by.clone(),
            shell: m.shell,
            scan: m.scan.clone(),
            override_reason: m.override_reason.clone(),
            managed: None,
        }
    }

    pub fn change_view(&self, c: &Change) -> ChangeView {
        ChangeView {
            id: c.id.clone(),
            op: c.op,
            name: c.name.clone(),
            definition: c.def.as_ref().map(mask_def),
            readonly_tools: c.readonly_tools.clone(),
            note: c.note.clone(),
            required_env: c.required_env.clone(),
            missing_env: self.missing(&c.required_env),
            by: c.by.clone(),
            at: c.at.clone(),
            shell: c.shell,
            warnings: c.warnings.clone(),
            source: c.source.clone(),
            scan: c.scan.clone(),
        }
    }

    /// Список проекта без секретов. `imported` — серверы MCP прода из импорта Cursor/Claude.
    pub fn list(&self, pid: &str, imported: &[Imported], auto_approve: bool) -> McpList {
        let s = self.load(pid);
        let meta = self.load_meta(pid);
        let mut servers: Vec<ServerView> = s.servers.iter().map(|(n, d)| self.view(n, d, &meta.servers.get(n).cloned().unwrap_or_default())).collect();
        for i in imported {
            servers.push(ServerView {
                name: i.name.clone(),
                transport: i.transport.clone(),
                command: i.command.clone(),
                args: vec![],
                url: None,
                env: vec![],
                headers: vec![],
                status: "unknown".into(),
                missing_env: vec![],
                required_env: vec![],
                tools: None,
                tool_names: vec![],
                probe_error: None,
                probe_stderr: None,
                probed_at: None,
                readonly_tools: i.read_tools.clone(),
                proposed_readonly: vec![],
                added: vec![],
                note: i.notes.first().cloned(),
                source: Some(i.source.clone()),
                added_by: "import".into(),
                shell: false,
                scan: None,
                override_reason: None,
                managed: Some(crate::ext::MANAGED_IMPORT.into()),
            });
        }
        McpList {
            project: pid.into(),
            servers,
            pending: s.pending.iter().map(|c| self.change_view(c)).collect(),
            changed_at: meta.changed_at,
            auto_approve,
            config_file: crate::env_resolve::tilde(&self.config_file(pid), &self.home),
            keys_file: crate::env_resolve::tilde(&self.keys_file(), &self.home),
        }
    }
}
