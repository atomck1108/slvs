//! Хранилище проекта: файлы определений и сведений, ждущие изменения, применение, ключи `keys.env`.

use super::*;

impl ProjectMcp {
    pub(super) fn load(&self, pid: &str) -> StoreFile {
        std::fs::read_to_string(self.config_file(pid)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    fn save(&self, pid: &str, s: &StoreFile) -> anyhow::Result<()> {
        write_private(&self.config_file(pid), &serde_json::to_string_pretty(s)?)?;
        Ok(())
    }
    pub(super) fn load_meta(&self, pid: &str) -> MetaFile {
        std::fs::read_to_string(self.meta_file(pid)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    fn save_meta(&self, pid: &str, m: &MetaFile) -> anyhow::Result<()> {
        write_private(&self.meta_file(pid), &serde_json::to_string_pretty(m)?)?;
        Ok(())
    }

    /// Значение переменной: `keys.env` → процесс → входная оболочка.
    pub fn lookup(&self, name: &str) -> Option<String> {
        let keys = desk_claude::cliproxy::parse_env_file(&self.keys_file());
        keys.get(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).or_else(|| self.env.var_wait(name).filter(|v| !v.trim().is_empty()))
    }

    pub(super) fn missing(&self, names: &[String]) -> Vec<String> {
        names.iter().filter(|n| self.lookup(n).is_none()).cloned().collect()
    }

    /// Изменение ждёт решения владельца.
    pub fn push_pending(&self, pid: &str, c: &Change) -> anyhow::Result<()> {
        let _g = self.lock.lock().unwrap();
        let mut s = self.load(pid);
        s.pending.retain(|x| x.name != c.name || x.op != c.op);
        s.pending.push(c.clone());
        self.save(pid, &s)
    }

    pub fn take_pending(&self, pid: &str, id: &str) -> anyhow::Result<Change> {
        let _g = self.lock.lock().unwrap();
        let mut s = self.load(pid);
        let i = s.pending.iter().position(|c| c.id == id).ok_or_else(|| anyhow!("Запроса {id} нет (уже решён?)"))?;
        let c = s.pending.remove(i);
        self.save(pid, &s)?;
        Ok(c)
    }

    pub fn pending(&self, pid: &str) -> Vec<Change> {
        self.load(pid).pending
    }

    /// Итог проверки безопасности ждущего изменения.
    pub fn set_scan(&self, pid: &str, id: &str, v: crate::security_scan::Verdict) -> anyhow::Result<Option<Change>> {
        let _g = self.lock.lock().unwrap();
        let mut s = self.load(pid);
        let Some(c) = s.pending.iter_mut().find(|c| c.id == id) else { return Ok(None) };
        c.scan = Some(v);
        let out = c.clone();
        self.save(pid, &s)?;
        Ok(Some(out))
    }

    /// Применить изменение. `approved_readonly` — «только чтение», которое подтвердил владелец
    /// (`None` — предложение куратора остаётся предложением).
    pub fn apply_change(&self, pid: &str, c: &Change, approved_readonly: Option<Vec<String>>) -> anyhow::Result<()> {
        self.apply_change_with(pid, c, approved_readonly, None)
    }

    pub fn apply_change_with(&self, pid: &str, c: &Change, approved_readonly: Option<Vec<String>>, override_reason: Option<String>) -> anyhow::Result<()> {
        let _g = self.lock.lock().unwrap();
        let mut s = self.load(pid);
        let mut meta = self.load_meta(pid);
        match c.op {
            Op::Remove => {
                s.servers.remove(&c.name);
                meta.servers.remove(&c.name);
            }
            Op::Add | Op::Update => {
                let def = c.def.clone().ok_or_else(|| anyhow!("Нет определения"))?;
                let (def, flavor_tools, added) = crate::prod_mcp::known_flavor(&c.name, &def).unwrap_or((def, vec![], vec![]));
                s.servers.insert(c.name.clone(), def);
                let m = meta.servers.entry(c.name.clone()).or_default();
                if c.op == Op::Add || m.added_by.is_empty() {
                    m.added_by = c.by.clone();
                    m.added_at = c.at.clone();
                }
                if c.note.is_some() {
                    m.note = c.note.clone();
                }
                m.flavor_tools = flavor_tools;
                m.added = added;
                m.required_env = c.required_env.clone();
                m.shell = c.shell;
                m.source = c.source.clone().or(m.source.take());
                m.probe = None;
                m.scan = c.scan.clone();
                m.override_reason = override_reason;
                match approved_readonly {
                    Some(list) => {
                        m.readonly_tools = list;
                        m.proposed_readonly.clear();
                    }
                    None if !c.readonly_tools.is_empty() => m.proposed_readonly = c.readonly_tools.clone(),
                    None => {}
                }
            }
        }
        s.pending.retain(|x| x.id != c.id);
        meta.changed_at = Some(crate::util::iso_now());
        self.save(pid, &s)?;
        self.save_meta(pid, &meta)
    }

    /// Владелец отмечает инструменты «только чтение» (без карточки разрешения).
    pub fn set_readonly(&self, pid: &str, name: &str, tools: Vec<String>) -> anyhow::Result<()> {
        let _g = self.lock.lock().unwrap();
        if !self.load(pid).servers.contains_key(name) {
            bail!("Сервера {name} нет в MCP проекта");
        }
        let mut meta = self.load_meta(pid);
        let m = meta.servers.entry(name.to_string()).or_default();
        m.readonly_tools = tools.into_iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        m.proposed_readonly.clear();
        meta.changed_at = Some(crate::util::iso_now());
        self.save_meta(pid, &meta)
    }

    pub fn save_probe(&self, pid: &str, name: &str, p: ProbeSummary) {
        let _g = self.lock.lock().unwrap();
        let mut meta = self.load_meta(pid);
        if let Some(m) = meta.servers.get_mut(name) {
            m.probe = Some(p);
            let _ = self.save_meta(pid, &meta);
        }
    }

    pub fn changed_at(&self, pid: &str) -> Option<String> {
        self.load_meta(pid).changed_at
    }

    /// Записать значения переменных в `keys.env` (0600): строки `ИМЯ=` заменяются, новые — в конец.
    pub fn set_keys(&self, values: &HashMap<String, String>) -> anyhow::Result<Vec<String>> {
        let mut names: Vec<String> = Vec::new();
        for (k, v) in values {
            if !valid_var(k) {
                bail!("«{k}» — не имя переменной");
            }
            if v.contains('\n') || v.contains('\r') {
                bail!("{k}: значение в одну строку");
            }
            if !v.trim().is_empty() {
                names.push(k.clone());
            }
        }
        if names.is_empty() {
            return Ok(names);
        }
        names.sort();
        let file = self.keys_file();
        let _g = self.lock.lock().unwrap();
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        for k in &names {
            let line = format!("{k}='{}'", values[k].trim());
            match lines.iter().position(|l| l.trim_start().strip_prefix(k.as_str()).is_some_and(|r| r.trim_start().starts_with('='))) {
                Some(i) => lines[i] = line,
                None => lines.push(line),
            }
        }
        let mut out = lines.join("\n");
        out.push('\n');
        write_private(&file, &out)?;
        Ok(names)
    }
}
