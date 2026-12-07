use super::*;

/// Где искать и куда писать. В тестах — временные папки.
#[derive(Debug, Clone)]
pub struct McpPaths {
    pub data_dir: PathBuf,
    pub home: PathBuf,
    /// `~/.claude.json` (или `$CLAUDE_CONFIG_DIR/.claude.json`).
    pub claude_json: PathBuf,
    /// Конфиги Claude Desktop (какие есть на этой ОС).
    pub desktop_configs: Vec<PathBuf>,
    /// Папки проекта: рабочая, доп. папки; `.mcp.json` в них и в репозиториях `repos_root/*`.
    pub project_dirs: Vec<PathBuf>,
    pub repos_root: Option<PathBuf>,
    /// `PATH` для поиска программ.
    pub path_dirs: Vec<PathBuf>,
    /// Общие настройки Cursor: `~/.cursor/mcp.json` (и `mcp.servers` в его `settings.json`).
    pub cursor_global: Vec<PathBuf>,
    /// Переменные для подстановок и `PATH` входной оболочки.
    pub vars: Vars,
    /// Имя файлов MCP прода проекта: `<id>-prod` (`mcp/<id>-prod.json`, `<id>-prod-mcp.env`).
    pub prefix: String,
}

type Lookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Откуда брать переменные для `${…}` и `PATH` входной оболочки (`env_resolve.rs`).
#[derive(Clone)]
pub struct Vars {
    pub(super) lookup: Lookup,
    login_path: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    pub(super) refresh: Arc<dyn Fn() + Send + Sync>,
    pub(super) login_info: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}

impl std::fmt::Debug for Vars {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Vars")
    }
}

impl Vars {
    pub fn none() -> Vars {
        Vars::fixed(Default::default(), None)
    }

    /// Готовые значения (тесты).
    pub fn fixed(map: std::collections::HashMap<String, String>, login_path: Option<String>) -> Vars {
        Vars {
            lookup: Arc::new(move |k| map.get(k).cloned()),
            login_path: Arc::new(move || login_path.clone()),
            refresh: Arc::new(|| {}),
            login_info: Arc::new(|| None),
        }
    }

    pub fn from_env(env: Arc<dyn crate::config::Env + Send + Sync>) -> Vars {
        let (e1, e2, e3) = (env.clone(), env.clone(), env);
        Vars {
            lookup: Arc::new(move |k| e1.var_wait(k)),
            login_path: Arc::new(move || e2.login_path()),
            refresh: Arc::new(move || e3.refresh_login()),
            login_info: Arc::new(|| {
                let login = desk_claude::shell_env::login();
                let i = login.info();
                if !i.enabled {
                    return None;
                }
                Some(match i.error {
                    Some(e) => format!("Входная оболочка {}: {e} — PATH и ключи из .zshrc недоступны", i.shell),
                    None if i.captured => format!("Входная оболочка {}: {} переменных", i.shell, i.vars),
                    None => format!("Входная оболочка {}: ещё снимается", i.shell),
                })
            }),
        }
    }

    pub fn get(&self, name: &str) -> Option<String> {
        (self.lookup)(name)
    }
}

/// Имя файлов MCP прода проекта: `<id>-prod`.
pub fn prefix_of(pid: &str) -> String {
    crate::ext::prod_prefix(pid).unwrap_or_else(|| format!("{pid}-prod"))
}

impl McpPaths {
    pub fn from_desk(config: &crate::config::DeskConfig, env: Arc<dyn crate::config::Env + Send + Sync>, data_dir: &Path) -> McpPaths {
        McpPaths::for_dirs(PathBuf::from(&config.claude.cwd), &config.claude.additional_directories, Some(&config.repos_root), config.default_project_id(), env, data_dir)
    }

    /// MCP прода проекта: его рабочая папка, доп. папки и папка репозиториев.
    pub fn for_project(p: &crate::config::WorkProject, env: Arc<dyn crate::config::Env + Send + Sync>, data_dir: &Path) -> McpPaths {
        let mut extra = p.claude.additional_directories.clone();
        extra.extend(p.repos.iter().cloned());
        McpPaths::for_dirs(PathBuf::from(&p.claude.cwd), &extra, p.repos_root.as_deref(), &p.id, env, data_dir)
    }

    fn for_dirs(cwd: PathBuf, extra: &[String], repos_root: Option<&str>, pid: &str, env: Arc<dyn crate::config::Env + Send + Sync>, data_dir: &Path) -> McpPaths {
        let home = env.home();
        let claude_json = env
            .var("CLAUDE_CONFIG_DIR")
            .filter(|s| !s.is_empty())
            .map(|d| PathBuf::from(d).join(".claude.json"))
            .unwrap_or_else(|| home.join(".claude.json"));
        let mut desktop_configs = vec![
            home.join(".config/Claude/claude_desktop_config.json"),
            home.join("Library/Application Support/Claude/claude_desktop_config.json"),
        ];
        if let Some(appdata) = env.var("APPDATA").filter(|s| !s.is_empty()) {
            desktop_configs.push(PathBuf::from(appdata).join("Claude").join("claude_desktop_config.json"));
        }
        let mut project_dirs = vec![cwd];
        project_dirs.extend(extra.iter().map(PathBuf::from));
        let path_dirs = env.var("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        let cursor_global = vec![home.join(".cursor/mcp.json"), home.join(".config/Cursor/User/settings.json")];
        McpPaths {
            data_dir: data_dir.to_path_buf(),
            claude_json,
            desktop_configs,
            project_dirs,
            repos_root: repos_root.filter(|r| !r.is_empty()).map(PathBuf::from),
            path_dirs,
            cursor_global,
            home,
            vars: Vars::from_env(env),
            prefix: prefix_of(pid),
        }
    }

    /// Папки проекта: рабочая, доп. папки, `repos_root` и его репозитории (без повторов).
    pub(super) fn own_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = self.project_dirs.clone();
        if let Some(root) = &self.repos_root {
            dirs.push(root.clone());
            if let Ok(entries) = std::fs::read_dir(root) {
                let mut repos: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
                repos.sort();
                dirs.extend(repos);
            }
        }
        let mut seen = HashSet::new();
        dirs.retain(|d| !d.as_os_str().is_empty() && seen.insert(d.clone()));
        dirs
    }

    fn keys_file(&self) -> PathBuf {
        self.data_dir.join(desk_claude::shell_env::KEYS_FILE_NAME)
    }

    /// Все файлы, от которых зависит импорт: поменялся любой (mtime) — импорт заново.
    fn source_files(&self) -> Vec<PathBuf> {
        let mut files = vec![self.claude_json.clone()];
        files.extend(self.desktop_configs.iter().cloned());
        files.extend(self.cursor_global.iter().cloned());
        for d in self.own_dirs() {
            files.push(d.join(".mcp.json"));
            files.push(d.join(".cursor/mcp.json"));
        }
        files.push(self.env_file());
        files.push(self.keys_file());
        files
    }

    pub(super) fn fingerprint(&self) -> Fingerprint {
        self.source_files().into_iter().map(|f| {
            let m = std::fs::metadata(&f).and_then(|m| m.modified()).ok();
            (f, m)
        }).collect()
    }

    /// Папки поиска программ: `PATH` входной оболочки, `PATH` процесса, `~/.local/bin` и т.п.
    pub fn search_path(&self) -> Vec<String> {
        let current = std::env::join_paths(&self.path_dirs).ok().map(|p| p.to_string_lossy().into_owned());
        desk_claude::shell_env::search_path((self.vars.login_path)().as_deref(), current.as_deref(), &self.home)
    }

    pub fn mcp_dir(&self) -> PathBuf {
        self.data_dir.join("mcp")
    }
    pub fn config_file(&self) -> PathBuf {
        self.mcp_dir().join(format!("{}.json", self.prefix))
    }
    pub(super) fn meta_file(&self) -> PathBuf {
        self.mcp_dir().join(format!("{}.meta.json", self.prefix))
    }
    pub fn env_file(&self) -> PathBuf {
        self.data_dir.join(format!("{}-mcp.env", self.prefix))
    }
    pub(super) fn wrapper(&self) -> PathBuf {
        self.mcp_dir().join(crate::ext::PROD_RUN_SCRIPT)
    }
    pub(super) fn dbhub_toml(&self) -> PathBuf {
        self.mcp_dir().join("dbhub.toml")
    }
    pub(super) fn dbhub_bin(&self) -> PathBuf {
        self.mcp_dir().join("dbhub").join("node_modules").join(".bin").join("dbhub")
    }

    /// Программа в PATH или в обычных местах установки (`~/.local/bin`, `~/go/bin`).
    pub(super) fn which(&self, name: &str) -> Option<PathBuf> {
        self.path_dirs
            .iter()
            .cloned()
            .chain([self.home.join(".local/bin"), self.home.join("go/bin"), self.home.join(".cargo/bin")])
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    }
}
