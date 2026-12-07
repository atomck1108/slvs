//! Окружение сервисов панели: `DATA_DIR/keys.env` (0600) → окружение процесса → входная оболочка.
//!
//! Из меню KDE у приложения нет переменных из `~/.zshrc` (`REDMINE_API_KEY`, `GITLAB_TOKEN`, `CLIPROXY_*`…).
//! [`ResolvedEnv`] — это [`Env`] для всех сервисов: недостающее берётся из `keys.env` и снимка
//! `$SHELL -lic` (`desk_claude::shell_env`). Снимок делается один раз в фоне при старте; `var` его не ждёт
//! (ранние чтения — как раньше, только процесс), `var_wait` — ждёт (Redmine, импорт MCP).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use desk_claude::shell_env::{self, LoginEnv, Resolver};

use crate::config::{Env, ProcessEnv};

pub struct ResolvedEnv {
    resolver: Resolver,
}

impl ResolvedEnv {
    /// Для сервера: общий снимок входной оболочки включается и начинается в фоне; шаблон `keys.env`.
    pub fn start(data_dir: &Path) -> ResolvedEnv {
        let login = shell_env::login();
        login.enable();
        login.warm();
        let keys = data_dir.join(shell_env::KEYS_FILE_NAME);
        if let Err(e) = ensure_keys_template(&keys) {
            tracing::warn!("не создать {}: {e}", keys.display());
        }
        ResolvedEnv { resolver: Resolver::new(Some(keys), login) }
    }

    /// Тесты: свой файл ключей, снимок и «процесс».
    pub fn with(keys_file: Option<PathBuf>, login: Arc<LoginEnv>, process: shell_env::ProcessLookup) -> ResolvedEnv {
        ResolvedEnv { resolver: Resolver::with_process(keys_file, login, process) }
    }

    pub fn resolver(&self) -> &Resolver {
        &self.resolver
    }
}

/// Шаблон `keys.env` (всё закомментировано), если файла нет. Существующий не трогается.
pub fn ensure_keys_template(path: &Path) -> std::io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
        f.write_all(shell_env::KEYS_TEMPLATE.as_bytes())
    }
    #[cfg(not(unix))]
    std::fs::write(path, shell_env::KEYS_TEMPLATE)
}

impl Env for ResolvedEnv {
    fn var(&self, name: &str) -> Option<String> {
        self.resolver.lookup(name, false).map(|(v, _)| v)
    }
    fn home(&self) -> PathBuf {
        ProcessEnv.home()
    }
    fn var_wait(&self, name: &str) -> Option<String> {
        self.resolver.lookup(name, true).map(|(v, _)| v)
    }
    fn origin(&self, name: &str) -> Option<String> {
        let (_, origin) = self.resolver.lookup(name, true)?;
        Some(match origin {
            shell_env::Origin::KeysFile => self.keys_file().map(|p| tilde(&p, &self.home())).unwrap_or_else(|| origin.label().into()),
            _ => origin.label().into(),
        })
    }
    fn refresh_login(&self) {
        self.resolver.login().refresh();
    }
    fn login_path(&self) -> Option<String> {
        self.resolver.login_path(true)
    }
    fn keys_file(&self) -> Option<PathBuf> {
        self.resolver.keys_file().map(Path::to_path_buf)
    }
}

/// `~/…` для путей в домашней папке (в сообщениях).
pub fn tilde(p: &Path, home: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn template_is_private_and_not_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("slvs/keys.env");
        ensure_keys_template(&f).unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.contains("# REDMINE_API_KEY="));
        assert!(desk_claude::cliproxy::parse_env_text(&text).is_empty(), "в шаблоне нет действующих переменных");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(&f, "REDMINE_API_KEY=mine\n").unwrap();
        ensure_keys_template(&f).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "REDMINE_API_KEY=mine\n");
    }

    #[test]
    fn origin_names_source_without_value() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = tmp.path().join("keys.env");
        std::fs::write(&keys, "GITLAB_TOKEN=glpat-secret\n").unwrap();
        let login = Arc::new(LoginEnv::fixed(HashMap::from([("REDMINE_API_KEY".to_string(), "rk-secret".to_string())])));
        let env = ResolvedEnv::with(Some(keys), login, Box::new(|k| (k == "BOTHUB_API_KEY").then(|| "bh-secret".to_string())));
        let o = env.origin("GITLAB_TOKEN").unwrap();
        assert!(o.ends_with("keys.env") && !o.contains("secret"), "{o}");
        assert_eq!(env.origin("REDMINE_API_KEY").as_deref(), Some("входная оболочка (~/.zshrc)"));
        assert_eq!(env.origin("BOTHUB_API_KEY").as_deref(), Some("окружение процесса"));
        assert_eq!(env.var("REDMINE_API_KEY").as_deref(), Some("rk-secret"));
        assert_eq!(env.origin("NOPE"), None);
    }
}
