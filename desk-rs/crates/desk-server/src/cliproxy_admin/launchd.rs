//! macOS: CLIProxy под launchd — LaunchAgent пользователя `local.slvs.cliproxy`.
//!
//! Процесс, который запускала сама панель, умирал вместе с приложением. Задание launchd живёт
//! отдельно от приложения: прокси переживает закрытие окна и ⌘Q, а `KeepAlive` поднимает его после
//! падения. Plist в `~/Library/LaunchAgents` — автозапуск при входе (аналог `systemctl --user
//! enable`); выключенный автозапуск — тот же plist в `DATA_DIR/launchd`, задание загружается
//! панелью и живёт до выхода из системы.
//!
//! Вызывается при `Ctx::launchd` (macOS). Сами команды — через `Ctx::run`, поэтому на Linux всё
//! проверяется на подделке `launchctl`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Context};

use super::core::{AdminState, Ctx, LAUNCHD_LABEL};
use super::detect::{Detected, UnitInfo};

const T: Duration = Duration::from_secs(20);
/// Метка в plist: файл создан панелью.
pub const PLIST_MARK: &str = "Создано S.L.V.S.";

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn unesc(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Текст plist: программа с `--config`, перезапуск после падения (`KeepAlive`), запуск при загрузке
/// задания, вывод — в журнал панели.
pub fn plist_text(bin: &Path, config: Option<&Path>, log: &Path) -> String {
    let mut args = vec![bin.to_string_lossy().into_owned()];
    if let Some(c) = config {
        args.push("--config".into());
        args.push(c.to_string_lossy().into_owned());
    }
    let args: String = args.iter().map(|a| format!("\t\t<string>{}</string>\n", esc(a))).collect();
    let wd = bin.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
    let log = esc(&log.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <!-- {PLIST_MARK} (Настройки → CLIProxy). Правки вручную сохраняются до следующего запуска из панели. -->\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>Label</key>\n\t<string>{LAUNCHD_LABEL}</string>\n\
         \t<key>ProgramArguments</key>\n\t<array>\n{args}\t</array>\n\
         \t<key>WorkingDirectory</key>\n\t<string>{}</string>\n\
         \t<key>RunAtLoad</key>\n\t<true/>\n\
         \t<key>KeepAlive</key>\n\t<true/>\n\
         \t<key>ThrottleInterval</key>\n\t<integer>5</integer>\n\
         \t<key>StandardOutPath</key>\n\t<string>{log}</string>\n\
         \t<key>StandardErrorPath</key>\n\t<string>{log}</string>\n\
         </dict>\n</plist>\n",
        esc(&wd)
    )
}

/// `ProgramArguments` из plist.
pub fn plist_args(text: &str) -> Vec<String> {
    let Some(rest) = text.split("<key>ProgramArguments</key>").nth(1) else { return vec![] };
    let Some(arr) = rest.split("</array>").next() else { return vec![] };
    let re = regex::Regex::new(r"(?s)<string>(.*?)</string>").unwrap();
    re.captures_iter(arr).map(|c| unesc(&c[1])).collect()
}

/// Состояние из `launchctl print`: `state = running` → `active`, PID процесса.
pub fn parse_print(text: &str) -> (String, Option<u32>) {
    let mut state = None;
    let mut pid = None;
    for l in text.lines() {
        // Только ключи задания (один отступ): во вложенных блоках (`endpoints`) свои `state`.
        let depth = l.len() - l.trim_start().len();
        if depth != 1 {
            continue;
        }
        let Some((k, v)) = l.trim().split_once(" = ") else { continue };
        match k {
            "state" if state.is_none() => state = Some(if v == "running" { "active".to_string() } else { v.to_string() }),
            "pid" if pid.is_none() => pid = v.trim().parse().ok().filter(|p| *p > 0),
            _ => {}
        }
    }
    (state.unwrap_or_else(|| "inactive".into()), pid)
}

async fn uid(ctx: &Ctx) -> anyhow::Result<String> {
    let o = ctx.run("id", &["-u"], Duration::from_secs(5)).await?;
    let id = o.stdout.trim().to_string();
    if !o.ok() || id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        bail!("не узнать uid пользователя: {}", o.reason());
    }
    Ok(id)
}

fn domain(uid: &str) -> String {
    format!("gui/{uid}")
}

fn target(uid: &str) -> String {
    format!("gui/{uid}/{LAUNCHD_LABEL}")
}

/// Задание загружено в launchd: `(состояние, PID)`; `None` — не загружено.
async fn print(ctx: &Ctx, uid: &str) -> Option<(String, Option<u32>)> {
    let o = ctx.run("launchctl", &["print", &target(uid)], Duration::from_secs(5)).await.ok()?;
    o.ok().then(|| parse_print(&o.stdout))
}

/// Plist, который сейчас лежит на диске, и включён ли автозапуск (лежит в LaunchAgents).
fn plist_on_disk(ctx: &Ctx) -> Option<(PathBuf, bool)> {
    [true, false].into_iter().map(|on| (ctx.launch_agent_path(on), on)).find(|(p, _)| p.is_file())
}

/// Наш LaunchAgent как «служба» вкладки: программа и конфиг из plist, состояние из launchd.
pub async fn unit(ctx: &Ctx) -> Option<UnitInfo> {
    let (path, on) = plist_on_disk(ctx)?;
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let args = plist_args(&text);
    let (active, main_pid) = match uid(ctx).await {
        Ok(id) => print(ctx, &id).await.unwrap_or(("inactive".into(), None)),
        Err(_) => ("inactive".into(), None),
    };
    Some(UnitInfo {
        name: LAUNCHD_LABEL.into(),
        path: Some(path),
        ours: true,
        managed: true,
        binary: args.first().map(PathBuf::from),
        config: super::detect::config_arg(args.get(1..).unwrap_or(&[])).map(PathBuf::from),
        working_dir: None,
        active: Some(active),
        enabled: Some(if on { "enabled" } else { "disabled" }.into()),
        main_pid,
    })
}

/// Перенести или записать plist туда, где ему место при этом положении автозапуска.
fn place_plist(ctx: &Ctx, autostart: bool, text: Option<&str>) -> anyhow::Result<PathBuf> {
    let path = ctx.launch_agent_path(autostart);
    let other = ctx.launch_agent_path(!autostart);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match text {
        Some(t) => std::fs::write(&path, t).with_context(|| format!("не записать {}", path.display()))?,
        // Перенос; между томами rename не проходит — копия (оригинал удаляется ниже).
        None if other.is_file() && !path.is_file() && std::fs::rename(&other, &path).is_err() => {
            std::fs::copy(&other, &path).with_context(|| format!("не записать {}", path.display()))?;
        }
        None => {}
    }
    if other.is_file() {
        std::fs::remove_file(&other).with_context(|| format!("не удалить {}", other.display()))?;
    }
    Ok(path)
}

/// Запустить заданием launchd: свежий plist (программа или конфиг могли смениться после
/// установки), `bootout` прежнего задания, `bootstrap` и `kickstart`.
pub async fn start(ctx: &Ctx, d: &Detected) -> anyhow::Result<()> {
    let bin = d.binary.as_deref().ok_or_else(|| anyhow!("CLIProxy не установлен"))?;
    let mut st = AdminState::load(ctx);
    let log = ctx.supervised_log();
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let path = place_plist(ctx, !st.autostart_off, Some(&plist_text(bin, d.config.as_deref().filter(|c| c.is_file()), &log)))?;
    let id = uid(ctx).await?;
    let path_s = path.to_string_lossy().into_owned();
    // Загруженное задание держит прежний plist: выгрузить (не загружено — не ошибка).
    if print(ctx, &id).await.is_some() {
        let _ = ctx.run("launchctl", &["bootout", &target(&id)], T).await;
    }
    // `bootout` завершается не сразу: `bootstrap` в это время отвечает «Input/output error».
    let mut last = String::new();
    let mut loaded = false;
    for i in 0..6 {
        if i > 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let o = ctx.run("launchctl", &["bootstrap", &domain(&id), &path_s], T).await?;
        if o.ok() {
            loaded = true;
            break;
        }
        last = o.reason();
    }
    if !loaded {
        bail!("launchctl bootstrap {}: {last}", path.display());
    }
    // RunAtLoad уже запускает; kickstart — на случай, если launchd отложил запуск.
    let _ = ctx.run("launchctl", &["kickstart", &target(&id)], T).await;
    st.supervised_pid = None;
    st.save(ctx)?;
    Ok(())
}

/// Остановить: выгрузить задание (иначе KeepAlive поднимет прокси снова).
pub async fn stop(ctx: &Ctx) -> anyhow::Result<()> {
    let id = uid(ctx).await?;
    if print(ctx, &id).await.is_none() {
        return Ok(());
    }
    let o = ctx.run("launchctl", &["bootout", &target(&id)], T).await?;
    if !o.ok() && print(ctx, &id).await.is_some() {
        bail!("launchctl bootout: {}", o.reason());
    }
    Ok(())
}

/// Автозапуск при входе: plist в `~/Library/LaunchAgents` (вкл) или в `DATA_DIR/launchd` (выкл).
/// Запущенное задание не трогается.
pub fn set_autostart(ctx: &Ctx, d: &Detected, on: bool) -> anyhow::Result<String> {
    let mut st = AdminState::load(ctx);
    let text = match plist_on_disk(ctx) {
        Some(_) => None,
        None => {
            let bin = d.binary.as_deref().ok_or_else(|| anyhow!("CLIProxy не установлен"))?;
            Some(plist_text(bin, d.config.as_deref().filter(|c| c.is_file()), &ctx.supervised_log()))
        }
    };
    place_plist(ctx, on, text.as_deref())?;
    st.autostart_off = !on;
    st.save(ctx)?;
    Ok(if on { format!("Автозапуск включён (LaunchAgent {LAUNCHD_LABEL}, при входе в macOS)") } else { "Автозапуск выключен; прокси работает до остановки".into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_round_trip_and_escaping() {
        let t = plist_text(Path::new("/Users/u/a & b/cli-proxy-api"), Some(Path::new("/Users/u/.cli-proxy-api/config.yaml")), Path::new("/Users/u/logs/cliproxy.log"));
        assert!(t.contains(PLIST_MARK));
        assert!(t.contains(&format!("<string>{LAUNCHD_LABEL}</string>")));
        assert!(t.contains("<key>KeepAlive</key>\n\t<true/>"), "{t}");
        assert!(t.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(t.contains("<string>/Users/u/a &amp; b</string>"), "рабочая папка экранирована");
        assert_eq!(plist_args(&t), ["/Users/u/a & b/cli-proxy-api", "--config", "/Users/u/.cli-proxy-api/config.yaml"]);
        assert_eq!(plist_args(&plist_text(Path::new("/x/cli-proxy-api"), None, Path::new("/l"))), ["/x/cli-proxy-api"]);
    }

    #[test]
    fn print_parsing() {
        let text = "gui/501/local.slvs.cliproxy = {\n\tactive count = 1\n\tpath = /Users/u/Library/LaunchAgents/local.slvs.cliproxy.plist\n\tstate = running\n\n\tprogram = /x/cli-proxy-api\n\tpid = 4242\n\tendpoints = {\n\t\tstate = waiting\n\t}\n}\n";
        assert_eq!(parse_print(text), ("active".into(), Some(4242)));
        assert_eq!(parse_print("x = {\n\tstate = not running\n\tpid = 0\n}\n"), ("not running".into(), None));
    }
}
