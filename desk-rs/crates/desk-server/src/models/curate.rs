use std::collections::{HashMap, HashSet};

use super::name::{parse_name, ModelName, MAJOR_SERIES};
use super::provider::{family_of, route_of};
use super::ModelEntry;

/// Сколько моделей маршрута (`cursor/*`, `bothub/*`) оставлять (решение владельца 22.11: «оставь до 50»).
pub const ROUTE_LIMIT: usize = 50;
/// Лимит Cursor — общий лимит маршрута.
pub const CURSOR_LIMIT: usize = ROUTE_LIMIT;

/// Правило «свежая и сильная» для маршрута: одно на Cursor (отбор списка) и Bothub (что добавлять
/// в провайдера CLIProxy, `cliproxy_admin/bothub_sync.rs`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curation {
    /// Префикс маршрута: `cursor`, `bothub`.
    pub route: &'static str,
    /// Убирать семейство Claude (через Cursor у Claude нет шелла и MCP; через Bothub есть).
    pub drop_claude: bool,
    pub limit: usize,
    /// Сколько новейших номеров основной версии серии брать: Cursor — два (`gpt-5.6` и `5.5`),
    /// Bothub — один (мест мало, прежние номера обычно уже есть в ручном списке).
    pub minors: usize,
}

pub const CURSOR: Curation = Curation { route: "cursor", drop_claude: true, limit: ROUTE_LIMIT, minors: 2 };
pub const BOTHUB: Curation = Curation { route: "bothub", drop_claude: false, limit: ROUTE_LIMIT, minors: 1 };

/// Что отобрало правило: `kept` — закреплённые и отобранные (в порядке отбора), `over_limit` —
/// прошли правило, но не поместились в лимит.
#[derive(Debug, Default, PartialEq)]
pub struct Selection {
    pub kept: Vec<String>,
    pub over_limit: Vec<String>,
}

impl Selection {
    /// В `kept`, пока их меньше `limit`, иначе в `over_limit`.
    pub(super) fn push_limited(&mut self, id: &str, limit: usize) {
        if self.kept.len() < limit {
            self.kept.push(id.to_string());
        } else {
            self.over_limit.push(id.to_string());
        }
    }
}

/// Уникальные id маршрута `route` в порядке списка.
pub(super) fn ids_on_route<'a>(ids: &'a [String], route: &str) -> Vec<&'a String> {
    let mut seen: HashSet<&str> = HashSet::new();
    ids.iter().filter(|id| route_of(id) == Some(route) && seen.insert(id.as_str())).collect()
}

/// Хвост id маршрута в нижнем регистре: `cursor/GPT-5` → `gpt-5`.
pub(super) fn route_tail(id: &str) -> String {
    id.split_once('/').map(|(_, t)| t).unwrap_or(id).to_ascii_lowercase()
}

/// Правило «свежая и сильная» для моделей маршрута `rule.route` из `ids` (полные id: `cursor/…`,
/// `bothub/…`; чужие не смотрятся). По шагам:
/// 1. Без семейства Claude, если `rule.drop_claude` (Cursor: на шлюзе Claude без шелла и MCP).
/// 2. Без `<маршрут>/default` — это автовыбор, а не модель.
/// 3. Без слабых уровней рассуждения (`-low`, `-none`, `-minimal`), маленьких моделей (`mini`,
///    `nano`, `flash`, `flashx`, `lite`, `haiku`, `small`, `tiny`, `micro`, `air` отдельной частью
///    имени, размер до 70B) и моделей не для чата (картинки, звук, эмбеддинги).
/// 4. Без вариантов: `-fast`, снимков по дате (`-0813`), `-preview` и меток (`:<хэш>`), если есть
///    та же модель без них; без `:free`, `:batch` и `-multi-agent` вообще.
/// 5. Без старых поколений: в серии (`gpt`, `grok`, `gemini`…) — только новейшая основная версия
///    и в ней `rule.minors` новейших номеров (Cursor, два: `grok-4.7` и `cursor-grok-4.6`, без 4.5;
///    `gpt-5.6` и `5.5`, без 5.4 и ниже; `gemini-4`, без 3.x). Свежесть — по `created` (секунды,
///    ключ — полный id), если он есть у всех моделей серии, иначе по номеру; дробная часть номера —
///    десятичная (`grok-4.20` старше `4.7`). Новейшее поколение видно и по закреплённым моделям.
/// 6. Не больше `rule.limit`. Сначала крупные серии ([`MAJOR_SERIES`] и известные семейства), потом
///    редкие; в каждой группе — новые поколения серий, которые уже есть среди закреплённых
///    (`gpt-6.2` при ручной `gpt-6.1`), затем другие модели этих серий, затем новые серии; внутри —
///    серии по очереди, в серии новейшее поколение и более сильный уровень.
///
/// `strong` — явно названные модели (цепочки запасных, `claude.models`, ручные у Bothub): остаются
/// всегда, даже Claude. `soft` — последние выбранные модели: их не отсекают шаги 2–6, но Claude при
/// `drop_claude` убирается. Закреплённые входят в лимит; если их одних больше, остаются все.
pub fn select(ids: &[String], created: &HashMap<String, i64>, rule: Curation, strong: &[String], soft: &[String]) -> Selection {
    use std::collections::VecDeque;
    let on_route = ids_on_route(ids, rule.route);
    let dropped = |id: &str| rule.drop_claude && family_of(id) == "claude";
    let all: HashSet<String> = on_route.iter().map(|id| route_tail(id)).collect();
    let mut out = Selection::default();
    for id in &on_route {
        if strong.contains(id) || (!dropped(id) && soft.contains(id)) {
            out.kept.push((*id).clone());
        }
    }
    let pinned: Vec<ModelName> = out.kept.iter().map(|id| parse_name(&route_tail(id))).collect();
    // Шаги 1–4.
    let mut candidates: Vec<(&String, ModelName)> = on_route
        .iter()
        .filter(|id| !dropped(id) && !out.kept.contains(id))
        .filter_map(|id| {
            let t = route_tail(id);
            let n = parse_name(&t);
            let fast_twin = n.fast && t.strip_suffix("-fast").is_some_and(|base| all.contains(base));
            let dated_twin = n.undated.as_ref().is_some_and(|u| all.contains(u));
            let tag_twin = n.tag.as_ref().is_some_and(|(base, tag)| matches!(tag.as_str(), "free" | "batch") || all.contains(base));
            let multi_agent = t.contains("multi-agent");
            let preview_twin = {
                let base: Vec<&str> = t.split('-').filter(|p| *p != "preview").collect();
                base.len() < t.split('-').count() && all.contains(&base.join("-"))
            };
            let variant = fast_twin || dated_twin || tag_twin || multi_agent || preview_twin;
            (t != "default" && !n.weak && !n.small && !n.not_chat && !variant).then_some((*id, n))
        })
        .collect();
    // Шаг 5: поколения каждой серии от новейшего. Свежесть — по `created` (когда модель вышла), если
    // он известен у всех моделей серии; иначе по номеру.
    // Серия → (поколение, `created`) её моделей.
    type Seen = Vec<(Vec<u32>, Option<i64>)>;
    let mut seen_gens: HashMap<String, Seen> = HashMap::new();
    let pinned_chat = out.kept.iter().zip(&pinned).filter(|(_, n)| !n.not_chat);
    for (id, n) in candidates.iter().map(|(id, n)| (*id, n)).chain(pinned_chat) {
        seen_gens.entry(n.series.clone()).or_default().push((n.generation.clone(), created.get(id.as_str()).copied()));
    }
    let order: HashMap<String, Vec<Vec<u32>>> = seen_gens
        .into_iter()
        .map(|(series, items)| {
            let dated = items.iter().all(|(_, at)| at.is_some());
            let mut gens: Vec<(Vec<u32>, i64)> = Vec::new();
            for (g, at) in items {
                let at = at.unwrap_or(0);
                match gens.iter_mut().find(|(x, _)| *x == g) {
                    Some(e) => e.1 = e.1.max(at),
                    None => gens.push((g, at)),
                }
            }
            gens.sort_by(|(a, at_a), (b, at_b)| if dated { at_b.cmp(at_a).then_with(|| b.cmp(a)) } else { b.cmp(a) });
            (series, gens.into_iter().map(|(g, _)| g).collect())
        })
        .collect();
    // Новейшая основная версия серии и `rule.minors` новейших номеров в ней.
    let newest: HashMap<&str, Vec<&Vec<u32>>> = order
        .iter()
        .map(|(series, gens)| {
            let major = gens.first().and_then(|g| g.first().copied());
            (series.as_str(), gens.iter().filter(|g| g.first().copied() == major).take(rule.minors.max(1)).collect())
        })
        .collect();
    // Подсерия крупной серии старше её новейшей основной версии (`deepseek-chat-v3.1` при `deepseek-v4`) —
    // тоже старое поколение.
    let top_major = |series: &str| newest.get(series).and_then(|g| g.first()).and_then(|g| g.first().copied());
    let outdated_sub = |n: &ModelName| {
        let word = n.series.split('-').next().unwrap_or("");
        word != n.series && n.generation.first().is_some_and(|m| top_major(word).is_some_and(|top| *m < top))
    };
    candidates.retain(|(_, n)| newest.get(n.series.as_str()).is_some_and(|g| g.contains(&&n.generation)) && !outdated_sub(n));
    // Шаг 6: очередь по ступеням, внутри — серии по очереди. Сначала крупные серии, потом редкие; в
    // каждой группе — новые поколения закреплённых серий, другие модели этих серий, новые серии.
    let pos = |n: &ModelName| order.get(&n.series).and_then(|gens| gens.iter().position(|g| *g == n.generation));
    let tier = |id: &str, n: &ModelName| -> u8 {
        let major = MAJOR_SERIES.contains(&n.series.split('-').next().unwrap_or("")) || family_of(id) != "other";
        let pinned_top = pinned.iter().filter(|p| !p.not_chat && p.series == n.series).filter_map(pos).min();
        let step = match pinned_top {
            Some(top) if pos(n).is_some_and(|p| p < top) => 0,
            Some(_) => 1,
            None => 2,
        };
        if major { step } else { 3 + step }
    };
    let mut candidates: Vec<(&String, ModelName, u8)> = candidates.into_iter().map(|(id, n)| { let t = tier(id, &n); (id, n, t) }).collect();
    candidates.sort_by(|(a, x, ta), (b, y, tb)| {
        ta.cmp(tb)
            .then_with(|| x.series.cmp(&y.series))
            .then_with(|| pos(x).cmp(&pos(y)))
            .then_with(|| y.effort.cmp(&x.effort))
            .then_with(|| created.get(b.as_str()).cmp(&created.get(a.as_str())))
            .then_with(|| a.cmp(b))
    });
    let mut tiers: Vec<Vec<VecDeque<&String>>> = vec![Vec::new(); 6];
    let mut last: Option<(u8, &str)> = None;
    for (id, n, t) in &candidates {
        if last != Some((*t, n.series.as_str())) {
            tiers[*t as usize].push(VecDeque::new());
            last = Some((*t, n.series.as_str()));
        }
        tiers[*t as usize].last_mut().expect("серия").push_back(id);
    }
    for mut by_series in tiers {
        loop {
            let mut any = false;
            for q in by_series.iter_mut() {
                if let Some(id) = q.pop_front() {
                    any = true;
                    out.push_limited(id, rule.limit);
                }
            }
            if !any {
                break;
            }
        }
    }
    out
}

/// Отбор моделей маршрута `rule.route` в списке панели ([`select`]). Другие модели не трогаются и
/// идут в прежнем порядке.
pub fn curate(models: Vec<ModelEntry>, rule: Curation, strong: &[String], soft: &[String]) -> Vec<ModelEntry> {
    let ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
    let kept: HashSet<String> = select(&ids, &HashMap::new(), rule, strong, soft).kept.into_iter().collect();
    models.into_iter().filter(|m| route_of(&m.id) != Some(rule.route) || kept.contains(&m.id)).collect()
}

/// Отбор моделей Cursor (у Cursor их сотни, решение владельца 22.11): правило [`select`] без Claude.
pub fn curate_cursor(models: Vec<ModelEntry>, strong: &[String], soft: &[String]) -> Vec<ModelEntry> {
    curate(models, CURSOR, strong, soft)
}
