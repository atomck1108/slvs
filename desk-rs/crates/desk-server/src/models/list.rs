use std::sync::Arc;
use std::time::Duration;

use super::{curate_cursor, ModelsInfo};

/// Список моделей для панели: из CLIProxy (кэш [`Models::get`]) с отбором Cursor
/// ([`curate_cursor`]). Закреплены модели цепочек запасных, `claude.models` и последние модели
/// проектов — закрепления читаются при каждом вызове, поэтому новая цепочка действует сразу.
pub async fn model_list(desk: &crate::Desk, fresh: bool) -> anyhow::Result<ModelsInfo> {
    let mut info = desk.models.get(desk.env.clone(), desk.config().claude.models.clone(), fresh).await?;
    let mut strong = desk.failover.named_models();
    strong.extend(desk.config().claude.models.iter().map(|m| m.id.clone()));
    let soft = desk.last_models.scope_models();
    info.models = curate_cursor(std::mem::take(&mut info.models), &strong, &soft);
    Ok(info)
}

/// Перечитать список моделей мимо кэша и сообщить фронту (`models-changed`): после (пере)запуска
/// CLIProxy, подъёма сторожем, установки и подключения провайдера. Возвращает id моделей.
pub async fn refresh(desk: &crate::Desk) -> Vec<String> {
    let ids = match model_list(desk, true).await {
        Ok(info) => info.models.into_iter().map(|m| m.id).collect(),
        Err(e) => {
            tracing::warn!("модели: не перечитать после перезапуска CLIProxy: {e:#}");
            vec![]
        }
    };
    desk.bus.emit(crate::types::DeskEvent::ModelsChanged);
    ids
}

/// Через сколько после запуска CLIProxy проверить список ещё раз: учётки и провайдеры прокси
/// поднимает не мгновенно, первый `/v1/models` бывает неполным.
pub const RECHECK_AFTER: [Duration; 2] = [Duration::from_secs(4), Duration::from_secs(15)];

/// После запуска CLIProxy или смены провайдера (hot-reload конфига идёт не мгновенно): перечитать
/// сразу и ещё [`RECHECK_AFTER`] в фоне; повторное событие — только если список изменился.
pub async fn refresh_after_start(desk: &Arc<crate::Desk>) {
    let mut prev = refresh(desk).await;
    let desk = desk.clone();
    tokio::spawn(async move {
        for d in RECHECK_AFTER {
            tokio::time::sleep(d).await;
            let Ok(info) = model_list(&desk, true).await else { continue };
            let ids: Vec<String> = info.models.into_iter().map(|m| m.id).collect();
            if ids != prev {
                desk.bus.emit(crate::types::DeskEvent::ModelsChanged);
                prev = ids;
            }
        }
    });
}
