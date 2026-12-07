//! Проверка определения сервера и изменения: имена, команда, URL, пути к секретам.

use super::*;

pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub(super) fn valid_var(name: &str) -> bool {
    let mut c = name.chars();
    c.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && c.all(|c| c.is_ascii_alphanumeric() || c == '_') && name.len() <= 64
}

// ---------- проверка определения ----------

const SHELLS: [&str; 11] = ["sh", "bash", "zsh", "dash", "fish", "ksh", "csh", "tcsh", "pwsh", "powershell", "cmd"];
const INTERPRETERS: [&str; 6] = ["python", "python3", "node", "perl", "ruby", "deno"];

/// Команда — строка оболочки или код интерпретатора: `sh -c …`, `bash -lc …`, `python -c …`, `node -e …`.
pub fn is_shell_string(command: &str, args: &[String]) -> bool {
    let base = Path::new(command).file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let base = base.trim_end_matches(".exe").to_string();
    let (base, args): (String, &[String]) = if base == "env" {
        // `env sh -c …`: первый аргумент без `-` и `=` — программа.
        match args.iter().position(|a| !a.starts_with('-') && !a.contains('=')) {
            Some(i) => (Path::new(&args[i]).file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default(), &args[i + 1..]),
            None => return false,
        }
    } else {
        (base, args)
    };
    let short_flag = |a: &str, ch: char| a.starts_with('-') && !a.starts_with("--") && a[1..].contains(ch);
    if SHELLS.contains(&base.as_str()) {
        return args.iter().any(|a| short_flag(a, 'c') || a.eq_ignore_ascii_case("/c") || a.eq_ignore_ascii_case("-command"));
    }
    let interp = INTERPRETERS.iter().any(|i| base == *i || (base.starts_with(i) && base[i.len()..].chars().all(|c| c.is_ascii_digit() || c == '.')));
    interp && args.iter().any(|a| short_flag(a, 'c') || short_flag(a, 'e') || a == "--eval" || a == "--command")
}

fn is_exec(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    p.is_file()
}

impl ProjectMcp {
    fn search_path(&self) -> Vec<String> {
        if let Some(s) = self.search.lock().unwrap().clone() {
            return s;
        }
        let current = self.env.var("PATH");
        desk_claude::shell_env::search_path(self.env.login_path().as_deref(), current.as_deref(), &self.home)
    }

    /// Пути к секретам: туда серверам нельзя.
    fn denied(&self) -> Vec<PathBuf> {
        let h = &self.home;
        let mut out: Vec<PathBuf> = [".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".password-store", ".netrc", ".pgpass", ".git-credentials", ".config/gcloud", ".config/gh", ".local/share/keyrings", ".cli-proxy-api"]
            .iter()
            .map(|p| h.join(p))
            .collect();
        out.push(self.data_dir.clone());
        out.extend(["/etc/shadow", "/etc/sudoers", "/etc/gshadow"].map(PathBuf::from));
        out
    }

    fn check_paths(&self, def: &Value) -> anyhow::Result<()> {
        let denied = self.denied();
        let home = self.home.to_string_lossy().into_owned();
        let mut bad: Option<String> = None;
        walk_strings(def, &mut |s| {
            if bad.is_some() {
                return;
            }
            let s = s.replace("${userHome}", &home).replace("$HOME", &home);
            let s = match s.strip_prefix("~/") {
                Some(r) => format!("{home}/{r}"),
                None => s,
            };
            for d in &denied {
                let d = d.to_string_lossy();
                // Значение целиком или флаг `--x=<путь>`: путь в папке секретов.
                let parts = std::iter::once(s.as_str()).chain(s.split_once('=').map(|(_, v)| v));
                for p in parts {
                    let tilde = p.replace("~/", &format!("{home}/"));
                    if tilde == *d || tilde.starts_with(&format!("{d}/")) {
                        bad = Some(d.to_string());
                    }
                }
            }
        });
        match bad {
            Some(d) => bail!("Путь к секретам ({}) в определении сервера запрещён", crate::env_resolve::tilde(Path::new(&d), &self.home)),
            None => Ok(()),
        }
    }

    /// Проверка и приведение определения: команда — полный путь существующей программы, HTTP — https или
    /// localhost, лишние ключи убираются. Возвращает определение, «строку оболочки» и предупреждения.
    pub fn validate(&self, def: &Value) -> anyhow::Result<(Value, bool, Vec<String>)> {
        let Some(obj) = def.as_object() else { bail!("Определение сервера — объект {{command,args,env}} или {{url,headers}}") };
        let mut out = Map::new();
        let mut warnings = Vec::new();
        let mut shell = false;
        let strings_map = |key: &str| -> anyhow::Result<Option<Map<String, Value>>> {
            match obj.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Object(m)) => {
                    for (k, v) in m {
                        if !v.is_string() {
                            bail!("{key}.{k}: значение — строка");
                        }
                        if key == "env" && !valid_var(k) {
                            bail!("env: «{k}» — не имя переменной");
                        }
                    }
                    Ok(Some(m.clone()))
                }
                _ => bail!("{key} — объект «имя: строка»"),
            }
        };
        match (obj.get("command"), obj.get("url")) {
            (Some(_), Some(_)) => bail!("Либо command (stdio), либо url (http/sse) — не оба"),
            (None, None) => bail!("Нужен command (stdio) или url (http/sse)"),
            (Some(cmd), None) => {
                let cmd = cmd.as_str().map(str::trim).filter(|c| !c.is_empty()).ok_or_else(|| anyhow!("command — строка"))?;
                let args: Vec<String> = match obj.get("args") {
                    None | Some(Value::Null) => vec![],
                    Some(Value::Array(a)) => a.iter().map(|x| x.as_str().map(String::from).ok_or_else(|| anyhow!("args — список строк"))).collect::<anyhow::Result<_>>()?,
                    _ => bail!("args — список строк"),
                };
                let expanded = match cmd.strip_prefix("~/") {
                    Some(r) => self.home.join(r).to_string_lossy().into_owned(),
                    None => cmd.to_string(),
                };
                let full = if expanded.contains('/') || expanded.contains('\\') {
                    let p = PathBuf::from(&expanded);
                    if !p.is_absolute() {
                        bail!("command: относительный путь {cmd} — нужен полный путь или имя программы из PATH");
                    }
                    if !desk_claude::shell_env::which_in(&expanded, &[]).is_some_and(|p| is_exec(&p)) {
                        bail!("command: {cmd} — нет такой программы (или она не исполняемая)");
                    }
                    p
                } else {
                    if expanded.contains(char::is_whitespace) {
                        bail!("command — одна программа без пробелов, аргументы — в args (строки оболочки не принимаются)");
                    }
                    desk_claude::shell_env::which_in(&expanded, &self.search_path()).ok_or_else(|| anyhow!("command: программа {cmd} не найдена в PATH (входной оболочки, ~/.local/bin, nvm…) — установите её или укажите полный путь"))?
                };
                let full = full.to_string_lossy().into_owned();
                shell = is_shell_string(&full, &args);
                if shell {
                    warnings.push("Команда — строка оболочки или интерпретатора: только с одобрения владельца.".into());
                }
                out.insert("command".into(), json!(full));
                if !args.is_empty() {
                    out.insert("args".into(), json!(args));
                }
                if let Some(env) = strings_map("env")? {
                    out.insert("env".into(), Value::Object(env));
                }
            }
            (None, Some(url)) => {
                let url = url.as_str().map(str::trim).filter(|u| !u.is_empty()).ok_or_else(|| anyhow!("url — строка"))?;
                let parsed = reqwest::Url::parse(url).map_err(|e| anyhow!("url: {e}"))?;
                let host = parsed.host_str().unwrap_or("").trim_matches(['[', ']']).to_ascii_lowercase();
                let local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1");
                match parsed.scheme() {
                    "https" => {}
                    "http" if local => {}
                    "http" => bail!("url: только https (http — только для localhost)"),
                    s => bail!("url: схема {s} не поддерживается (https или http://localhost)"),
                }
                let t = obj.get("type").or_else(|| obj.get("transport")).and_then(Value::as_str).unwrap_or("http").to_ascii_lowercase();
                let t = match t.as_str() {
                    "sse" => "sse",
                    "http" | "streamable-http" | "streamable_http" => "http",
                    other => bail!("type: http или sse, а не {other}"),
                };
                out.insert("type".into(), json!(t));
                out.insert("url".into(), json!(url));
                if let Some(h) = strings_map("headers")? {
                    out.insert("headers".into(), Value::Object(h));
                }
            }
        }
        let def = Value::Object(out);
        self.check_paths(&def)?;
        Ok((def, shell, warnings))
    }

    /// Изменение по вводу: проверка имени и определения. `taken` — имена, которые уже заняты (импорт MCP прода).
    pub fn prepare(&self, pid: &str, p: Proposal, by: &str, taken: &HashSet<String>) -> anyhow::Result<Change> {
        let name = p.name.trim().to_string();
        if !valid_name(&name) {
            bail!("Имя сервера: латиница, цифры, - и _, до 40 символов");
        }
        if RESERVED.contains(&name.as_str()) {
            bail!("Имя {name} занято панелью");
        }
        let store = self.load(pid);
        let exists = store.servers.contains_key(&name);
        let op = p.op.unwrap_or(if exists { Op::Update } else { Op::Add });
        match op {
            Op::Add if exists => bail!("Сервер {name} уже есть — update_mcp меняет его"),
            Op::Add if taken.contains(&name) => bail!("Имя {name} занято сервером из импорта MCP прода"),
            Op::Update | Op::Remove if !exists => bail!("Сервера {name} нет в MCP проекта"),
            _ => {}
        }
        let mut required: Vec<String> = Vec::new();
        for n in &p.required_env {
            let n = n.trim();
            if !valid_var(n) {
                bail!("required_env: «{n}» — не имя переменной");
            }
            if !required.iter().any(|r| r == n) {
                required.push(n.to_string());
            }
        }
        let (def, shell, warnings) = match (&op, &p.def) {
            (Op::Remove, _) => (None, false, vec![]),
            (_, Some(d)) => {
                let (d, shell, w) = self.validate(d)?;
                for r in refs_of(&d) {
                    if !required.contains(&r) {
                        required.push(r);
                    }
                }
                (Some(d), shell, w)
            }
            (_, None) => bail!("Нужно определение сервера: command (+args, env) или url (+headers)"),
        };
        let mut readonly: Vec<String> = p.readonly_tools.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        readonly.dedup();
        Ok(Change {
            id: format!("mcp-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
            op,
            name,
            def,
            readonly_tools: readonly,
            note: p.note.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()),
            required_env: required,
            by: by.into(),
            at: crate::util::iso_now(),
            shell,
            warnings,
            source: p.source,
            scan: None,
        })
    }
}
