use std::path::PathBuf;

/// Окружение, из которого читается конфиг (в тестах — подменное).
pub trait Env {
    fn var(&self, name: &str) -> Option<String>;
    fn home(&self) -> PathBuf;
    /// Как [`Env::var`], но дождаться снимка входной оболочки, если он ещё идёт (`env_resolve.rs`).
    fn var_wait(&self, name: &str) -> Option<String> {
        self.var(name)
    }
    /// Откуда взялась переменная (только название источника, без значения).
    fn origin(&self, name: &str) -> Option<String> {
        self.var(name).map(|_| "окружение процесса".into())
    }
    /// Снять окружение входной оболочки заново (кнопки «Проверить», «Импортировать»).
    fn refresh_login(&self) {}
    /// `PATH` входной оболочки (`None` — нет снимка).
    fn login_path(&self) -> Option<String> {
        None
    }
    /// `DATA_DIR/keys.env`, если панель его читает.
    fn keys_file(&self) -> Option<PathBuf> {
        None
    }
}

/// Настоящее окружение процесса.
pub struct ProcessEnv;

impl Env for ProcessEnv {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
    fn home(&self) -> PathBuf {
        dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
    }
}
