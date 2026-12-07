//! Слияние списка провайдера со списком Bothub (без сети): чат и модели изображений.

use super::*;

/// Итог слияния списка провайдера со списком Bothub.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub models: Vec<ProviderModel>,
    pub auto: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub over_limit: Vec<String>,
    pub stale_manual: Vec<String>,
    /// Отклонённые владельцем (прежние и новые).
    pub rejected: Vec<String>,
}

fn route_id(name: &str) -> String {
    format!("{PROVIDER}/{name}")
}

/// Слияние (без сети). `current` — модели провайдера, `auto` — учёт панели, `upstream` — id Bothub,
/// `created` — когда модель вышла (id Bothub → секунды, из `/models`), `pinned` — закреплённые
/// модели панели (`bothub/<имя или alias>`), `rejected` — отклонённые владельцем.
///
/// Модель из учёта, которой нет у провайдера, удалил владелец: она становится отклонённой и больше
/// не добавляется. Пустой список провайдера за удаление не считается (скорее сбой чтения).
pub fn plan(current: &[ProviderModel], auto: &[String], rejected: &[String], upstream: &[String], created: &HashMap<String, i64>, pinned: &[String], rule: Curation) -> Plan {
    let have: HashSet<String> = current.iter().map(|m| m.name.clone()).collect();
    let mut out = Plan { rejected: rejected.to_vec(), ..Plan::default() };
    if !current.is_empty() {
        for name in auto {
            if !have.contains(name) && !out.rejected.contains(name) {
                out.rejected.push(name.clone());
            }
        }
    }
    let upstream: Vec<&String> = upstream.iter().filter(|n| !out.rejected.contains(n)).collect();
    let created: HashMap<String, i64> = created.iter().map(|(k, v)| (route_id(k), *v)).collect();
    let is_auto = |m: &ProviderModel| auto.contains(&m.name) && m.alias.as_ref().is_none_or(|a| *a == m.name);
    let is_pinned = |m: &ProviderModel| pinned.contains(&route_id(&m.name)) || m.alias.as_ref().is_some_and(|a| pinned.contains(&route_id(a)));
    let manual: Vec<String> = current.iter().filter(|m| !is_auto(m)).map(|m| route_id(&m.name)).collect();
    let held: Vec<String> = current.iter().filter(|m| is_auto(m) && is_pinned(m)).map(|m| route_id(&m.name)).collect();
    let strong: Vec<String> = manual.iter().chain(&held).cloned().collect();
    let ids: Vec<String> = upstream.iter().map(|n| route_id(n)).chain(strong.iter().cloned()).collect();
    let sel = select(&ids, &created, rule, &strong, &[]);
    let kept: HashSet<&str> = sel.kept.iter().map(String::as_str).collect();
    let bare = |id: &str| id.strip_prefix(&format!("{PROVIDER}/")).unwrap_or(id).to_string();

    for m in current {
        if !is_auto(m) || kept.contains(route_id(&m.name).as_str()) {
            if is_auto(m) {
                out.auto.push(m.name.clone());
            }
            out.models.push(m.clone());
        } else {
            out.removed.push(m.name.clone());
        }
    }
    for id in &sel.kept {
        let name = bare(id);
        if !have.contains(&name) {
            out.models.push(ProviderModel::new(&name, Some(&name)));
            out.auto.push(name.clone());
            out.added.push(name);
        }
    }
    out.over_limit = sel.over_limit.iter().map(|id| bare(id)).collect();
    // Ручные, которые правило не взяло бы само (без лимита): подсказка владельцу.
    let all: Vec<String> = upstream.iter().map(|n| route_id(n)).chain(manual.iter().cloned()).collect();
    let fresh = select(&all, &created, Curation { limit: usize::MAX, ..rule }, &held, &[]);
    let fresh: HashSet<&str> = fresh.kept.iter().map(String::as_str).collect();
    out.stale_manual = current.iter().filter(|m| !is_auto(m) && !is_pinned(m) && !fresh.contains(route_id(&m.name).as_str())).map(|m| m.name.clone()).collect();
    out
}

/// Слияние моделей изображений (без сети): как [`plan`], но с [`select_images`] и лимитом
/// [`IMAGE_LIMIT`]. `current` — модели провайдера с `image: true`, `upstream` — модели изображений
/// Bothub (`None` — каталог недоступен: ничего не меняется), `provider_empty` — у провайдера нет
/// моделей вообще (скорее сбой чтения: удалённых владельцем не ищем). Новые пишутся с `image: true`.
#[allow(clippy::too_many_arguments)]
pub fn plan_images(current: &[ProviderModel], provider_empty: bool, auto: &[String], rejected: &[String], upstream: Option<&[String]>, created: &HashMap<String, i64>, pinned: &[String]) -> Plan {
    let Some(upstream) = upstream else {
        return Plan { models: current.to_vec(), auto: auto.to_vec(), rejected: rejected.to_vec(), ..Plan::default() };
    };
    let have: HashSet<String> = current.iter().map(|m| m.name.clone()).collect();
    let mut out = Plan { rejected: rejected.to_vec(), ..Plan::default() };
    if !provider_empty {
        for name in auto {
            if !have.contains(name) && !out.rejected.contains(name) {
                out.rejected.push(name.clone());
            }
        }
    }
    let created: HashMap<String, i64> = created.iter().map(|(k, v)| (route_id(k), *v)).collect();
    let is_auto = |m: &ProviderModel| auto.contains(&m.name) && m.alias.as_ref().is_none_or(|a| *a == m.name);
    let is_pinned = |m: &ProviderModel| pinned.contains(&route_id(&m.name)) || m.alias.as_ref().is_some_and(|a| pinned.contains(&route_id(a)));
    let strong: Vec<String> = current.iter().filter(|m| !is_auto(m) || is_pinned(m)).map(|m| route_id(&m.name)).collect();
    let ids: Vec<String> = upstream.iter().filter(|n| !out.rejected.contains(n)).map(|n| route_id(n)).chain(strong.iter().cloned()).collect();
    let sel = select_images(&ids, &created, PROVIDER, &strong, IMAGE_LIMIT);
    let kept: HashSet<&str> = sel.kept.iter().map(String::as_str).collect();
    let bare = |id: &str| id.strip_prefix(&format!("{PROVIDER}/")).unwrap_or(id).to_string();
    for m in current {
        if !is_auto(m) || kept.contains(route_id(&m.name).as_str()) {
            if is_auto(m) {
                out.auto.push(m.name.clone());
            }
            out.models.push(m.clone());
        } else {
            out.removed.push(m.name.clone());
        }
    }
    for id in &sel.kept {
        let name = bare(id);
        if !have.contains(&name) {
            out.models.push(ProviderModel { image: Some(true), ..ProviderModel::new(&name, Some(&name)) });
            out.auto.push(name.clone());
            out.added.push(name);
        }
    }
    out.over_limit = sel.over_limit.iter().map(|id| bare(id)).collect();
    out
}

/// Модели провайдера с возвращённым `image: true`: модель изображений по каталогу Bothub, записанная
/// под своим именем (alias нет или равен имени), но без флага — его стирают прежние сборки панели
/// и редакторы конфига. Без флага она заняла бы место в лимите чата и встала бы в список дважды.
/// Возвращает модели и имена, которым флаг вернули.
pub(super) fn restore_image_flags(models: &[ProviderModel], image_up: Option<&[String]>) -> (Vec<ProviderModel>, Vec<String>) {
    let mut flagged = Vec::new();
    let out = models
        .iter()
        .map(|m| {
            let lost = m.image.is_none() && m.alias.as_ref().is_none_or(|a| *a == m.name) && image_up.is_some_and(|up| up.contains(&m.name));
            if !lost {
                return m.clone();
            }
            flagged.push(m.name.clone());
            ProviderModel { image: Some(true), ..m.clone() }
        })
        .collect();
    (out, flagged)
}
