//! Фоновые задачи: длинный опрос `getUpdates` и периодическая сверка с реестром.

use super::*;

// ---------- фоновые задачи ----------

/// Опрос `getUpdates` и сверка с реестром; без токена ждут его появления.
pub fn spawn(desk: &Arc<Desk>) -> tokio::task::JoinHandle<()> {
    let (d1, d2) = (desk.clone(), desk.clone());
    tokio::spawn(async move {
        let poll = tokio::spawn(poll_loop(d1));
        let sync = tokio::spawn(sync_loop(d2));
        let _ = tokio::join!(poll, sync);
    })
}

async fn wait_or_restart(rx: &mut watch::Receiver<u64>, secs: u64) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_secs(secs)) => true,
        r = rx.changed() => r.is_ok(),
    }
}

async fn poll_loop(desk: Arc<Desk>) {
    let tg = desk.telegram.clone();
    let mut rx = tg.gen.subscribe();
    let mut backoff = 1u64;
    loop {
        rx.borrow_and_update();
        let Some(bot) = tg.bot() else {
            if rx.changed().await.is_err() {
                return;
            }
            continue;
        };
        if tg.status.lock().unwrap().bot.is_none() {
            let _ = tg.refresh_bot().await;
        }
        let offset = tg.st.lock().unwrap().offset;
        let secs = tg.poll_secs.load(Ordering::SeqCst);
        let r = tokio::select! {
            r = bot.get_updates(offset, secs) => r,
            r = rx.changed() => {
                if r.is_err() {
                    return;
                }
                continue;
            }
        };
        match r {
            Ok(updates) => {
                backoff = 1;
                tg.status.lock().unwrap().connected = true;
                for u in &updates {
                    if let Some(id) = u["update_id"].as_i64() {
                        tg.set_offset(id + 1);
                    }
                    tg.handle_update(&desk, &bot, u).await;
                }
                if !updates.is_empty() {
                    tg.save();
                }
            }
            Err(BotError::Retry(s)) => {
                if !wait_or_restart(&mut rx, s).await {
                    return;
                }
            }
            Err(e) => {
                tg.warn("опрос", &e);
                let pause = if e == BotError::Unauthorized { 60 } else { backoff };
                backoff = (backoff * 2).min(60);
                if !wait_or_restart(&mut rx, pause).await {
                    return;
                }
            }
        }
    }
}

async fn sync_loop(desk: Arc<Desk>) {
    let tg = desk.telegram.clone();
    let mut events = desk.bus.subscribe();
    let mut rx = tg.gen.subscribe();
    loop {
        let tick = *tg.tick.lock().unwrap();
        tokio::select! {
            ev = events.recv() => match ev {
                Ok(DeskEvent::ApprovalNew { .. } | DeskEvent::ApprovalResolved { .. } | DeskEvent::UpdateChanged { .. }) => {}
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            },
            _ = tokio::time::sleep(tick) => {}
            _ = tg.poke.notified() => {}
            r = rx.changed() => if r.is_err() { return },
        }
        tg.reconcile(&desk).await;
        tg.reconcile_update(&desk, false).await;
    }
}
