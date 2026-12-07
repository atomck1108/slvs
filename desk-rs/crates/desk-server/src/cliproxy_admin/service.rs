//! Запуск, остановка и автозапуск: юнит systemd пользователя (свой или принятый юнит владельца),
//! на macOS — LaunchAgent (`launchd.rs`), без них — процесс, который запускает и держит сама панель.

use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, bail, Context};

use super::core::{AdminState, Ctx, OUR_UNIT, UNIT_MARK};
use super::detect::{self, Detected};
use super::launchd;

const T: Duration = Duration::from_secs(20);

async fn systemctl(ctx: &Ctx, args: &[&str]) -> anyhow::Result<()> {
    let mut all = vec!["--user"];
    all.extend_from_slice(args);
    let o = ctx.run("systemctl", &all, T).await?;
    if !o.ok() {
        bail!("systemctl --user {}: {}", args.join(" "), o.reason());
    }
    Ok(())
}

async fn kill(ctx: &Ctx, pid: u32) -> anyhow::Result<()> {
    let pid_s = pid.to_string();
    let o = if cfg!(windows) {
        ctx.run("taskkill", &["/PID", &pid_s, "/T", "/F"], Duration::from_secs(5)).await?
    } else {
        ctx.run("kill", &["-TERM", &pid_s], Duration::from_secs(5)).await?
    };
    if !o.ok() {
        bail!("не остановить процесс {pid}: {}", o.reason());
    }
    // Ждём, пока процесс выйдет (до 5 с).
    for _ in 0..25 {
        if !detect::pid_alive(ctx, pid) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(())
}

/// Подождать, пока прокси откроет порт.
pub async fn wait_ready(ctx: &Ctx, host: &str, port: u16) -> bool {
    let deadline = tokio::time::Instant::now() + ctx.ready_timeout;
    while tokio::time::Instant::now() < deadline {
        if detect::port_open(host, port).await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    false
}

/// Запустить процесс без systemd: вывод — в `DATA_DIR/logs/cliproxy.log`, своя группа процессов
/// (переживает перезапуск панели).
fn spawn_supervised(ctx: &Ctx, bin: &Path, config: Option<&Path>) -> anyhow::Result<u32> {
    let log = ctx.supervised_log();
    if let Some(d) = log.parent() {
        std::fs::create_dir_all(d)?;
    }
    let out = std::fs::OpenOptions::new().create(true).append(true).open(&log)?;
    let err = out.try_clone()?;
    let mut cmd = desk_claude::command::std_command(bin);
    if let Some(c) = config {
        cmd.arg("--config").arg(c);
    }
    cmd.current_dir(bin.parent().unwrap_or(Path::new("/"))).stdin(std::process::Stdio::null()).stdout(out).stderr(err);
    // Windows: без консоли и своей группой (Ctrl+C панели прокси не гасит).
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let child = cmd.spawn().with_context(|| format!("не запустить {}", bin.display()))?;
    let pid = child.id();
    // Ребёнка не ждём: зомби уберёт поток.
    std::thread::spawn(move || {
        let mut c = child;
        let _ = c.wait();
    });
    Ok(pid)
}

/// Остановить прокси: юнит, если панель им управляет, и процесс вне юнита.
pub async fn stop(ctx: &Ctx, d: &Detected) -> anyhow::Result<()> {
    let unit = d.managed_unit();
    if d.launchd {
        launchd::stop(ctx).await?;
    } else if let Some(u) = unit.filter(|_| d.systemd) {
        systemctl(ctx, &["stop", &u.name]).await?;
    }
    if let Some(p) = &d.process {
        let unit_pid = unit.and_then(|u| u.main_pid);
        if Some(p.pid) != unit_pid && detect::pid_alive(ctx, p.pid) {
            kill(ctx, p.pid).await?;
        }
    }
    let mut st = AdminState::load(ctx);
    if st.supervised_pid.take().is_some() {
        st.save(ctx)?;
    }
    Ok(())
}

/// Запустить: LaunchAgent (macOS), юнитом, если он есть, иначе процессом панели.
pub async fn start(ctx: &Ctx, d: &Detected) -> anyhow::Result<String> {
    if d.reachable && d.process.is_some() {
        return Ok("Уже запущен".into());
    }
    if d.launchd {
        launchd::start(ctx, d).await?;
    } else if let Some(u) = d.managed_unit().filter(|_| d.systemd) {
        systemctl(ctx, &["start", &u.name]).await?;
    } else {
        let bin = d.binary.as_deref().ok_or_else(|| anyhow!("CLIProxy не установлен"))?;
        let pid = spawn_supervised(ctx, bin, d.config.as_deref().filter(|c| c.is_file()))?;
        let mut st = AdminState::load(ctx);
        st.supervised_pid = Some(pid);
        st.save(ctx)?;
    }
    if wait_ready(ctx, &d.host, d.port).await {
        Ok("Запущен".into())
    } else {
        bail!("Не открыл порт {} за {} с: смотрите журнал", d.port, ctx.ready_timeout.as_secs())
    }
}

pub async fn restart(ctx: &Ctx, d: &Detected) -> anyhow::Result<String> {
    if let Some(u) = d.managed_unit().filter(|_| d.systemd) {
        // Процесс, запущенный мимо юнита, занимает порт: сначала его.
        if let Some(p) = d.process.as_ref().filter(|p| Some(p.pid) != u.main_pid) {
            kill(ctx, p.pid).await?;
        }
        systemctl(ctx, &["restart", &u.name]).await?;
        return if wait_ready(ctx, &d.host, d.port).await { Ok("Перезапущен".into()) } else { bail!("После перезапуска порт {} не открылся", d.port) };
    }
    stop(ctx, d).await?;
    let mut d2 = d.clone();
    d2.process = None;
    d2.reachable = false;
    start(ctx, &d2).await.map(|_| "Перезапущен".into())
}

/// Текст нашего юнита.
pub fn unit_text(bin: &Path, config: Option<&Path>) -> String {
    let q = |p: &Path| format!("\"{}\"", p.to_string_lossy().replace('"', "\\\""));
    let cfg = config.map(|c| format!(" --config {}", q(c))).unwrap_or_default();
    let wd = bin.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "%h".into());
    format!(
        "{UNIT_MARK} (Настройки → CLIProxy). Правки вручную сохраняются, пока файл не удалён.\n\
         [Unit]\nDescription=CLIProxyAPI (S.L.V.S.)\nAfter=network-online.target\n\n\
         [Service]\nType=simple\nWorkingDirectory={wd}\nExecStart={}{cfg}\nRestart=on-failure\nRestartSec=3\n\n\
         [Install]\nWantedBy=default.target\n",
        q(bin)
    )
}

// ---------- автозапуск на Windows ----------

/// Ключ автозапуска пользователя: без прав администратора, видно в «Диспетчер задач → Автозагрузка».
pub const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE: &str = "SLVS CLIProxyAPI";
/// Аргумент окна панели: запустить прокси без консоли и выйти (`desk_server::win_setup`).
pub const AUTOSTART_ARG: &str = "--cliproxy-autostart";

/// Включён ли автозапуск ключом Run (только Windows).
pub async fn run_key_enabled(ctx: &Ctx) -> Option<bool> {
    if !cfg!(windows) {
        return None;
    }
    Some(ctx.run("reg", &["query", RUN_KEY, "/v", RUN_VALUE], Duration::from_secs(5)).await.is_ok_and(|o| o.ok()))
}

/// Строка автозапуска: сама панель (`slvs.exe`) с [`AUTOSTART_ARG`] — консольное окно прокси не мелькает.
pub fn run_key_command(exe: &Path) -> String {
    format!("\"{}\" {AUTOSTART_ARG}", exe.display())
}

async fn run_key_set(ctx: &Ctx, d: &Detected, on: bool) -> anyhow::Result<String> {
    if !on {
        let o = ctx.run("reg", &["delete", RUN_KEY, "/v", RUN_VALUE, "/f"], T).await?;
        if !o.ok() && run_key_enabled(ctx).await == Some(true) {
            bail!("reg delete: {}", o.reason());
        }
        return Ok("Автозапуск выключен; прокси работает до остановки".into());
    }
    d.binary.as_deref().ok_or_else(|| anyhow!("CLIProxy не установлен"))?;
    let exe = std::env::current_exe().context("не узнать путь к программе панели")?;
    let o = ctx.run("reg", &["add", RUN_KEY, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", &run_key_command(&exe), "/f"], T).await?;
    if !o.ok() {
        bail!("reg add: {}", o.reason());
    }
    Ok("Автозапуск включён (при входе в Windows)".into())
}

/// Включить автозапуск. Свой юнит создаётся, только если нет чужого: чужой предлагаем принять.
pub async fn enable(ctx: &Ctx, d: &Detected) -> anyhow::Result<String> {
    if cfg!(windows) {
        return run_key_set(ctx, d, true).await;
    }
    if d.launchd {
        return launchd::set_autostart(ctx, d, true);
    }
    if !d.systemd {
        bail!("systemd пользователя недоступен: автозапуск не настроить, панель запускает прокси сама");
    }
    let unit = match d.managed_unit() {
        Some(u) => u.name.clone(),
        None => {
            if let Some(foreign) = d.units.iter().find(|u| !u.ours) {
                bail!("Уже есть юнит {} — нажмите «Использовать его», чтобы панель управляла им", foreign.name);
            }
            if let Some(p) = detect::our_unit_clobber_risk(ctx) {
                bail!("{} уже есть и создан не панелью — не перезаписываю", p.display());
            }
            let bin = d.binary.as_deref().ok_or_else(|| anyhow!("CLIProxy не установлен"))?;
            let dir = ctx.user_unit_dir();
            std::fs::create_dir_all(&dir)?;
            let path = dir.join(OUR_UNIT);
            std::fs::write(&path, unit_text(bin, d.config.as_deref().filter(|c| c.is_file()))).with_context(|| format!("не записать {}", path.display()))?;
            systemctl(ctx, &["daemon-reload"]).await?;
            let mut st = AdminState::load(ctx);
            st.unit = Some(OUR_UNIT.into());
            st.save(ctx)?;
            OUR_UNIT.to_string()
        }
    };
    systemctl(ctx, &["enable", &unit]).await?;
    Ok(format!("Автозапуск включён ({unit})"))
}

pub async fn disable(ctx: &Ctx, d: &Detected) -> anyhow::Result<String> {
    if cfg!(windows) {
        return run_key_set(ctx, d, false).await;
    }
    if d.launchd {
        return launchd::set_autostart(ctx, d, false);
    }
    let u = d.managed_unit().ok_or_else(|| anyhow!("Панель не управляет юнитом"))?;
    systemctl(ctx, &["disable", &u.name]).await?;
    Ok(format!("Автозапуск выключен ({}); прокси работает до остановки", u.name))
}

/// Принять существующий юнит владельца: панель будет запускать и останавливать его.
pub fn adopt(ctx: &Ctx, d: &Detected, name: &str) -> anyhow::Result<String> {
    let u = d.units.iter().find(|u| u.name == name).ok_or_else(|| anyhow!("Нет юнита {name}"))?;
    let mut st = AdminState::load(ctx);
    st.unit = Some(u.name.clone());
    st.save(ctx)?;
    Ok(format!("Панель управляет юнитом {name}; файл юнита не менялся"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_has_mark_and_quotes() {
        let t = unit_text(Path::new("/home/u/a b/cli-proxy-api"), Some(Path::new("/home/u/c.yaml")));
        assert!(t.starts_with(UNIT_MARK));
        assert!(t.contains("ExecStart=\"/home/u/a b/cli-proxy-api\" --config \"/home/u/c.yaml\""));
        let u = detect::parse_unit(OUR_UNIT, None, &t);
        assert!(u.ours);
        assert_eq!(u.binary.unwrap(), Path::new("/home/u/a b/cli-proxy-api"));
    }
}
