//! Сверка моделей: одна сверка, запуск из панели и без неё.

use super::*;

/// Что нужно сверке от панели.
#[derive(Clone)]
pub struct Inputs {
    /// Каталог с `features` ([`CATALOG_URL`]); `None` — модели изображений не трогаются.
    pub catalog_url: Option<String>,
    /// `bothubUsage.upstream` — куда идёт прослойка.
    pub relay_upstream: String,
    /// `BOTHUB_API_KEY`, если у провайдера в CLIProxy ключа нет.
    pub env_key: Option<String>,
    pub pinned: Vec<String>,
}

/// Одна сверка: без `dry` меняет провайдера и учёт, запоминает итог.
pub async fn sync(api: &Api<'_>, data_dir: &Path, inputs: &Inputs, trigger: &str, dry: bool) -> Report {
    let _one = RUNNING.lock().await;
    let mut ledger = load(data_dir);
    let mut report = Report { at: crate::util::iso_now(), trigger: trigger.into(), dry, limit: BOTHUB.limit, ..Report::default() };
    let mut secrets: Vec<String> = inputs.env_key.iter().cloned().collect();
    match sync_inner(api, &mut ledger, inputs, dry, &mut report, &mut secrets).await {
        Ok(()) => report.ok = true,
        Err(e) => {
            let msg = redact(&format!("{e:#}"), &secrets);
            tracing::warn!("Модели Bothub: список не менялся — {msg}");
            report.error = Some(msg);
        }
    }
    if !dry {
        ledger.last = Some(report.clone());
        save(data_dir, &ledger);
    }
    report
}

async fn sync_inner(api: &Api<'_>, ledger: &mut Ledger, inputs: &Inputs, dry: bool, report: &mut Report, secrets: &mut Vec<String>) -> anyhow::Result<()> {
    let read = || async move { api.mgmt(reqwest::Method::GET, "/openai-compatibility", None).await.and_then(|v| source(&v).ok_or_else(|| anyhow!("В CLIProxy нет провайдера {PROVIDER}"))) };
    let src = read().await?;
    let key = src.key.clone().or_else(|| inputs.env_key.clone()).ok_or_else(|| anyhow!("У провайдера {PROVIDER} нет ключа API"))?;
    secrets.push(key.clone());
    let Upstream { ids: upstream, created } = fetch(api.ctx, &models_url(&src.base_url, &inputs.relay_upstream), &key, secrets).await?;
    report.upstream = upstream.len();
    if upstream.len() < MIN_MODELS {
        bail!("Bothub отдал {} моделей (меньше {MIN_MODELS}) — ответ странный", upstream.len());
    }
    if dry {
        report.upstream_models = upstream.clone();
    }
    // Модальность — из каталога; без него чат отбирается по именам, картинки не трогаются.
    let catalog = match &inputs.catalog_url {
        Some(url) => fetch_catalog(api.ctx, url, &key, secrets).await.map_err(|e| redact(&format!("{e:#}"), secrets)),
        None => Err("адрес каталога Bothub не задан".to_string()),
    };
    let (chat_up, image_up): (Vec<String>, Option<Vec<String>>) = match &catalog {
        Ok(kinds) => (
            upstream.iter().filter(|id| kinds.get(*id).is_none_or(|k| *k == Kind::Chat)).cloned().collect(),
            Some(upstream.iter().filter(|id| kinds.get(*id) == Some(&Kind::Image)).cloned().collect()),
        ),
        Err(e) => {
            tracing::warn!("Модели Bothub: модели изображений не менялись — {e}");
            report.images.error = Some(e.clone());
            (upstream.clone(), None)
        }
    };
    // Список провайдера перечитывается прямо перед записью: владелец мог править его, пока шёл запрос.
    let src = if dry { src } else { read().await? };
    let (models, flagged) = restore_image_flags(&src.models, image_up.as_deref());
    let (img_cur, chat_cur): (Vec<ProviderModel>, Vec<ProviderModel>) = models.into_iter().partition(ProviderModel::is_image);
    let p = plan(&chat_cur, &ledger.auto, &ledger.rejected, &chat_up, &created, &inputs.pinned, BOTHUB);
    let image_auto: Vec<String> = match &image_up {
        Some(up) if !ledger.image_synced => img_cur.iter().filter(|m| m.alias.as_ref().is_none_or(|a| *a == m.name) && up.contains(&m.name)).map(|m| m.name.clone()).collect(),
        _ => ledger.image_auto.clone(),
    };
    // Имя уже занято моделью чата (ручная запись с другим alias) — второй раз не добавляется.
    let image_free: Option<Vec<String>> = image_up.as_ref().map(|up| up.iter().filter(|n| !chat_cur.iter().any(|m| m.name == **n)).cloned().collect());
    let ip = plan_images(&img_cur, src.models.is_empty(), &image_auto, &ledger.image_rejected, image_free.as_deref(), &created, &inputs.pinned);
    // Без префикса модели Bothub в `/v1/models` голые (`gpt-5`, а не `bothub/gpt-5`): панель не
    // узнаёт в них Bothub, а одноимённые модели учёток CLIProxy с ними смешиваются.
    report.prefix_fixed = !has_prefix(src.prefix.as_deref());
    let changed = report.prefix_fixed || !(p.added.is_empty() && p.removed.is_empty() && ip.added.is_empty() && ip.removed.is_empty() && flagged.is_empty());
    if !dry && changed {
        let models: Vec<ProviderModel> = p.models.iter().chain(&ip.models).cloned().collect();
        let edit = mgmt::ProviderEdit { name: PROVIDER.into(), base_url: src.base_url.clone(), prefix: Some(prefix_or_default(src.prefix.as_deref())), disabled: None, api_key: None, models: Some(models) };
        mgmt::save_provider(api, &edit).await?;
        tracing::info!("Модели Bothub: добавлены {:?}, убраны {:?}; изображения: добавлены {:?}, убраны {:?}, флаг image возвращён {:?}, префикс возвращён: {}", p.added, p.removed, ip.added, ip.removed, flagged, report.prefix_fixed);
    }
    report.images = ImageReport {
        before: img_cur.iter().map(|m| m.name.clone()).collect(),
        models: ip.models.iter().map(|m| m.name.clone()).collect(),
        upstream: image_up.as_ref().map_or(0, Vec::len),
        total: ip.models.len(),
        limit: IMAGE_LIMIT,
        added: ip.added,
        removed: ip.removed,
        over_limit: ip.over_limit,
        rejected: ip.rejected.clone(),
        flagged,
        error: report.images.error.take(),
    };
    if !dry {
        ledger.image_synced |= image_up.is_some();
        ledger.image_auto = ip.auto;
        ledger.image_rejected = ip.rejected;
    }
    report.total = p.models.len();
    report.added = p.added;
    report.removed = p.removed;
    report.over_limit = p.over_limit;
    report.stale_manual = p.stale_manual;
    report.rejected = p.rejected.clone();
    if !dry {
        ledger.auto = p.auto;
        ledger.rejected = p.rejected;
    }
    Ok(())
}

static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) fn has_prefix(prefix: Option<&str>) -> bool {
    prefix.map(str::trim).is_some_and(|p| !p.is_empty())
}

/// Префикс провайдера: свой, если задан, иначе `bothub` — по нему панель узнаёт модели Bothub
/// (`bothub/<модель>`: группа, подпись, оплата по факту, цепочки `bothub/*`).
pub(super) fn prefix_or_default(prefix: Option<&str>) -> String {
    prefix.map(str::trim).filter(|p| !p.is_empty()).unwrap_or(PROVIDER).to_string()
}

/// Закреплённые модели панели: цепочки запасных, `claude.models`, последние выбранные.
fn pinned(desk: &crate::desk::Desk) -> Vec<String> {
    let mut out = desk.failover.named_models();
    out.extend(desk.config().claude.models.iter().map(|m| m.id.clone()));
    out.extend(desk.last_models.scope_models());
    out
}

pub(super) fn inputs_of(desk: &crate::desk::Desk) -> Inputs {
    Inputs { catalog_url: Some(CATALOG_URL.into()), relay_upstream: desk.bothub.config.upstream.clone(), env_key: crate::cliproxy::env_or_keys(&*desk.env, KEY_NAME), pinned: pinned(desk) }
}

/// Сверка из панели (кнопка, график, старт). Список провайдера изменился — кэш списка моделей
/// панели перечитывается сразу, а не через минуту.
pub async fn run(desk: &crate::desk::Desk, trigger: &str, dry: bool) -> Report {
    let ctx = Ctx::from_desk(desk);
    let d = super::super::detect::detect(&ctx).await;
    let report = run_with(&ctx, &d, &desk.paths.data_dir, &inputs_of(desk), trigger, dry).await;
    if report.ok && !dry && (report.prefix_fixed || !report.added.is_empty() || !report.removed.is_empty() || !report.images.added.is_empty() || !report.images.removed.is_empty()) {
        // Кэш моделей перечитан, фронт обновляет списки без перезагрузки страницы.
        crate::models::refresh(desk).await;
    }
    report
}

/// [`run`] без панели: CLIProxy уже найден (`d`).
pub async fn run_with(ctx: &Ctx, d: &super::super::detect::Detected, data_dir: &Path, inputs: &Inputs, trigger: &str, dry: bool) -> Report {
    if !d.reachable {
        let report = Report { at: crate::util::iso_now(), trigger: trigger.into(), dry, limit: BOTHUB.limit, error: Some("CLIProxy не запущен".into()), ..Report::default() };
        tracing::warn!("Модели Bothub: список не менялся — CLIProxy не запущен");
        if !dry {
            let mut l = load(data_dir);
            l.last = Some(report.clone());
            save(data_dir, &l);
        }
        return report;
    }
    sync(&Api::new(ctx, &d.base_url), data_dir, inputs, trigger, dry).await
}
