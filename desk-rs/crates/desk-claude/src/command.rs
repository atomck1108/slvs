//! Запуск программ одинаково на всех ОС.
//!
//! На Linux и macOS [`std_command`] и [`tokio_command`] — просто `Command::new`. На Windows:
//! - программа без пути ищется в `PATH` с расширениями `PATHEXT`: сам `Command` дописывает только
//!   `.exe`, а `npm`, `yarn`, `npx` и Claude Code из npm — это `.cmd`;
//! - процесс запускается без консольного окна (`CREATE_NO_WINDOW`): окно панели — GUI-приложение,
//!   и каждый `git` иначе мигал бы чёрной консолью.
//!
//! [`shell_command`] — строка команды пользователя (проверки ворот, подготовка рабочей копии):
//! `sh -c` на Unix, на Windows — `bash` из Git for Windows (он же нужен Claude Code), без него `cmd /C`.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Разделитель списков папок (`PATH`).
pub const PATH_SEP: char = if cfg!(windows) { ';' } else { ':' };

/// Распаковщик архивов: на Windows — системный `tar.exe` (bsdtar, умеет `.zip`), а не GNU tar из Git
/// for Windows, который может стоять в `PATH` раньше и `.zip` не читает.
pub fn tar_program() -> String {
    if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let tar = Path::new(&root).join("System32").join("tar.exe");
        if tar.is_file() {
            return tar.to_string_lossy().into_owned();
        }
    }
    "tar".into()
}

/// `std::process::Command` для программы (см. модуль).
pub fn std_command(program: impl AsRef<OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(resolve(program.as_ref()));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// `tokio::process::Command` для программы (см. модуль).
pub fn tokio_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    #[allow(unused_mut)]
    let mut cmd = tokio::process::Command::new(resolve(program.as_ref()));
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Команда оболочки для строки `script` (см. модуль).
pub fn shell_command(script: &str) -> tokio::process::Command {
    let (program, args) = shell_argv(script);
    let mut cmd = tokio_command(program);
    cmd.args(args);
    cmd
}

/// Программа и аргументы оболочки для строки `script`.
pub fn shell_argv(script: &str) -> (OsString, Vec<String>) {
    if cfg!(windows) {
        if let Some(bash) = git_bash() {
            return (bash.into_os_string(), vec!["-c".into(), script.into()]);
        }
        return ("cmd".into(), vec!["/C".into(), script.into()]);
    }
    ("sh".into(), vec!["-c".into(), script.into()])
}

/// `bash.exe` из Git for Windows: `CLAUDE_CODE_GIT_BASH_PATH` (так его ищет и Claude Code), рядом с
/// `git.exe` из `PATH`, обычные папки установки. `bash.exe` из System32 (WSL) не подходит.
pub fn git_bash() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let mut candidates = Vec::new();
    if let Some(git) = which(OsStr::new("git")) {
        // …\Git\cmd\git.exe или …\Git\bin\git.exe → …\Git\bin\bash.exe
        if let Some(root) = git.parent().and_then(Path::parent) {
            candidates.push(root.join("bin").join("bash.exe"));
        }
    }
    for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var) {
            let base = PathBuf::from(base);
            candidates.push(base.join("Git").join("bin").join("bash.exe"));
            candidates.push(base.join("Programs").join("Git").join("bin").join("bash.exe"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Путь для запуска: на Windows — найденный в `PATH` файл с расширением из `PATHEXT`, иначе как есть.
pub fn resolve(program: &OsStr) -> OsString {
    if cfg!(windows) {
        if let Some(p) = which(program) {
            return p.into_os_string();
        }
    }
    program.to_os_string()
}

/// Программа в `PATH` процесса (на Windows — и с расширениями `PATHEXT`). Имя с путём — как есть, если файл есть.
pub fn which(program: &OsStr) -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    which_in_dirs(program, &dirs)
}

/// Программа в папках `dirs` (см. [`which`]).
pub fn which_in_dirs(program: &OsStr, dirs: &[PathBuf]) -> Option<PathBuf> {
    let p = Path::new(program);
    if p.is_absolute() || p.components().count() > 1 {
        return candidates(p).into_iter().find(|c| c.is_file());
    }
    dirs.iter().flat_map(|d| candidates(&d.join(p))).find(|c| c.is_file())
}

/// Имена файла для программы: на Windows без расширения — с каждым из `PATHEXT`, иначе — сам путь.
pub fn candidates(p: &Path) -> Vec<PathBuf> {
    if !cfg!(windows) || p.extension().is_some() {
        return vec![p.to_path_buf()];
    }
    pathext().into_iter().map(|ext| PathBuf::from(format!("{}{ext}", p.display()))).collect()
}

/// Расширения исполняемых файлов Windows (`PATHEXT`, по умолчанию `.EXE;.CMD;.BAT;.COM`), `.exe` первым.
fn pathext() -> Vec<String> {
    let raw = std::env::var("PATHEXT").unwrap_or_default();
    let mut exts: Vec<String> = raw.split(';').map(|e| e.trim().to_ascii_lowercase()).filter(|e| e.starts_with('.')).collect();
    if exts.is_empty() {
        exts = [".exe", ".cmd", ".bat", ".com"].map(String::from).to_vec();
    }
    exts.sort_by_key(|e| e != ".exe");
    exts.dedup();
    exts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_finds_by_name_and_path() {
        let dir = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) { "tool.cmd" } else { "tool" };
        std::fs::write(dir.path().join(name), "").unwrap();
        let dirs = vec![dir.path().to_path_buf()];
        assert_eq!(which_in_dirs(OsStr::new("tool"), &dirs), Some(dir.path().join(name)));
        assert_eq!(which_in_dirs(OsStr::new("nope"), &dirs), None);
        assert_eq!(which_in_dirs(dir.path().join(name).as_os_str(), &[]), Some(dir.path().join(name)));
    }

}
