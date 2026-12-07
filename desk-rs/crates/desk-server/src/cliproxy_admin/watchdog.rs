//! Сторож CLIProxy (macOS): при старте панели и раз в минуту — жив ли прокси; лежит — поднять
//! (LaunchAgent, `launchd.rs`) и перечитать модели. Не трогает прокси, который владелец остановил
//! кнопкой «Остановить», и не установленный. Неудачи — реже (до 10 минут).
//!
//! KeepAlive launchd поднимает упавший процесс и сам; сторож нужен, когда задания нет: автозапуск
//! выключен и Mac перезагружен, задание выгрузили (`launchctl bootout`), launchd бросил
//! перезапуски.
//!
//! На Linux и Windows не запускается: там прокси держат systemd и ключ Run, как раньше.

use std::sync::Arc;
use std::time::Duration;

use super::core::{AdminState, Ctx};
use super::detect::{self, Detected};
use super::service;

/// Первая проверка — вскоре после старта панели.
pub const FIRST_DELAY: Duration = Duration::from_secs(3);
pub const EVERY: Duration = Duration::from_secs(60);
const MAX_DELAY: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Порт открыт.
    Alive,
    NotInstalled,
    /// Нет `config.yaml`: запускать нечего (его создаёт установка).
    NoConfig,
    /// Остановлен кнопкой «Остановить».
    StoppedByUser,
    /// Должен работать, но не отвечает — поднять.
    Down,
}

pub fn verdict(d: &Detected, st: &AdminState) -> Verdict {
    if d.reachable {
        Verdict::Alive
    } else if d.binary.is_none() {
        Verdict::NotInstalled
    } else if !d.config_exists {
        Verdict::NoConfig
    } else if st.stopped_by_user {
        Verdict::StoppedByUser
    } else {
        Verdict::Down
    }
}

/// Пауза до следующей проверки: после неудачных подъёмов — вдвое дольше каждый раз, до 10 минут.
pub fn next_delay(failures: u32) -> Duration {
    EVERY.saturating_mul(1u32 << failures.min(4)).min(MAX_DELAY)
}

/// Одна проверка: `Ok(true)` — прокси был внизу и поднят.
pub async fn check(ctx: &Ctx) -> anyhow::Result<bool> {
    let d = detect::detect(ctx).await;
    if verdict(&d, &AdminState::load(ctx)) != Verdict::Down {
        return Ok(false);
    }
    tracing::warn!("CLIProxy не отвечает на {}:{} — сторож поднимает его", d.host, d.port);
    service::start(ctx, &d).await?;
    Ok(true)
}

/// Фоновая задача сервера. На Linux и Windows — пустая.
pub fn spawn(desk: &Arc<crate::desk::Desk>) -> tokio::task::JoinHandle<()> {
    let desk = desk.clone();
    tokio::spawn(async move {
        if !Ctx::from_desk(&desk).launchd {
            return;
        }
        let mut delay = FIRST_DELAY;
        let mut failures = 0u32;
        loop {
            tokio::time::sleep(delay).await;
            let started = {
                let _g = super::ACTION.lock().await;
                check(&Ctx::from_desk(&desk)).await
            };
            match started {
                Ok(true) => {
                    failures = 0;
                    tracing::info!("CLIProxy поднят сторожем");
                    crate::models::refresh_after_start(&desk).await;
                }
                Ok(false) => failures = 0,
                Err(e) => {
                    failures += 1;
                    tracing::warn!("CLIProxy: сторож не поднял прокси (попытка {failures}): {e:#}");
                }
            }
            delay = next_delay(failures);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn verdicts() {
        let up = Detected { binary: Some(PathBuf::from("/x")), config_exists: true, reachable: true, ..Default::default() };
        let st = AdminState::default();
        assert_eq!(verdict(&up, &st), Verdict::Alive);
        let down = Detected { reachable: false, ..up.clone() };
        assert_eq!(verdict(&down, &st), Verdict::Down);
        assert_eq!(verdict(&down, &AdminState { stopped_by_user: true, ..Default::default() }), Verdict::StoppedByUser);
        assert_eq!(verdict(&Detected { binary: None, ..down.clone() }, &st), Verdict::NotInstalled);
        assert_eq!(verdict(&Detected { config_exists: false, ..down }, &st), Verdict::NoConfig);
    }

    #[test]
    fn backoff() {
        assert_eq!(next_delay(0), EVERY);
        assert_eq!(next_delay(1), EVERY * 2);
        assert_eq!(next_delay(3), EVERY * 8);
        assert_eq!(next_delay(30), MAX_DELAY);
    }
}
