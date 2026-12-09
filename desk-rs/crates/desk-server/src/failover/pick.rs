use super::*;

// ---------- выбор модели ----------

/// Что известно о доступности моделей сейчас.
pub struct Availability<'a> {
    pub models: &'a [ModelEntry],
    /// Claude остановлен на 95 % (до сброса).
    pub claude_stopped: bool,
    /// Модели с оплатой по факту можно брать: `router.allowPaid` или BotHub явно в цепочке роли
    /// ([`paid_consent`]).
    pub allow_paid: bool,
    pub cooldowns: &'a BTreeMap<String, Cooldown>,
    pub no_tools: &'a [String],
    pub now: DateTime<Utc>,
}

pub(super) fn route(model: Option<&str>) -> &'static str {
    crate::provider_health::route_key(model)
}

fn lacks_tools(id: &str, extra: &[String]) -> bool {
    let id = id.to_ascii_lowercase();
    NO_TOOLS.iter().any(|p| id.contains(p)) || extra.iter().any(|p| !p.is_empty() && id.contains(p.as_str()))
}

/// Модель BotHub без префикса: CLIProxy отдаёт модели провайдера с `prefix: "bothub"` и как
/// `bothub/<id>`, и как `<id>` (`owned_by: bothub`). Платит за неё тот же BotHub.
fn bothub_unprefixed(m: &ModelEntry) -> bool {
    m.owned_by.as_deref().is_some_and(|o| o.eq_ignore_ascii_case("bothub"))
}

/// Запись цепочки — BotHub: группа `bothub/*` или модель `bothub/<id>`.
pub(super) fn is_bothub_entry(entry: &str) -> bool {
    entry == "bothub/*" || crate::models::route_of(entry) == Some("bothub")
}

/// Цепочка сама разрешает оплату по факту: владелец поставил в неё BotHub (в панели или в конфиге).
/// Встроенная цепочка (`auto`) — нет: там BotHub по-прежнему только с `router.allowPaid`.
pub fn paid_consent(chain: &[String], source: &str) -> bool {
    source != "auto" && chain.iter().any(|e| is_bothub_entry(e))
}

impl Availability<'_> {
    fn cooled(&self, key: &str) -> Option<&Cooldown> {
        self.cooldowns.get(key).filter(|c| parse(&c.until).is_some_and(|u| u > self.now))
    }

    /// Почему модель сейчас не годится; `None` — годится.
    pub fn unavailable(&self, model: Option<&str>, _role: Role) -> Option<String> {
        let r = route(model);
        if is_claude_subscription(model) && self.claude_stopped {
            return Some("Claude остановлен на пороге лимита".into());
        }
        if let Some(c) = self.cooled(r) {
            return Some(c.reason.clone());
        }
        let mut paid = r == "bothub";
        if let Some(id) = model {
            if let Some(c) = self.cooled(&format!("model:{id}")) {
                return Some(c.reason.clone());
            }
            match self.models.iter().find(|m| m.id == id) {
                Some(m) if !m.available => return Some(m.exhausted.clone().unwrap_or_else(|| "учётка недоступна".into())),
                Some(m) if bothub_unprefixed(m) => {
                    // Копия модели BotHub без префикса: остывание и деньги — как у всего BotHub.
                    if let Some(c) = self.cooled("bothub") {
                        return Some(c.reason.clone());
                    }
                    paid = true;
                }
                Some(_) => {}
                // Алиасы Claude Code есть всегда; модели нет в списке CLIProxy — не берём.
                None if !self.models.is_empty() && !is_claude_subscription(Some(id)) => return Some("нет в списке CLIProxy".into()),
                None => {}
            }
            // Без вызова инструментов не годится никому: и чат панели — сессия Claude Code, которая
            // читает файлы и запускает команды (а не только куратор и агент доски).
            if lacks_tools(id, self.no_tools) {
                return Some("без вызова инструментов".into());
            }
        }
        if paid && !self.allow_paid {
            return Some("оплата по факту — нужно router.allowPaid или BotHub в цепочке".into());
        }
        None
    }
}

/// Сколько моделей берёт одна группа цепочки (`cursor/*` и т. п.): у Cursor и BotHub их сотни,
/// а переключению хватает десятка лучших — дальше в цепочке другие провайдеры.
pub const GROUP_LIMIT: usize = 10;

/// Раскрыть группы цепочки (`cursor/*`, `bothub/*`, `claude/*`, `*`) в модели из списка CLIProxy:
/// сначала того же семейства, что и `preferred`, не больше [`GROUP_LIMIT`] от группы, без моделей,
/// которые не умеют разговор (эмбеддинги, картинки). Повторы убраны, порядок цепочки сохранён.
pub fn expand(chain: &[String], preferred: Option<&str>, models: &[ModelEntry]) -> Vec<String> {
    let family = preferred.map(crate::models::family_of).unwrap_or("claude");
    let mut out: Vec<String> = Vec::new();
    let push = |id: &str, out: &mut Vec<String>| {
        if !out.iter().any(|x| x == id) {
            out.push(id.to_string());
        }
    };
    for entry in chain {
        let group = |m: &ModelEntry| -> bool {
            match entry.as_str() {
                // Без копий BotHub без префикса: они — те же `bothub/*`, платные по факту, и
                // попадали в хвост мимо согласия на оплату (`gpt-oss-120b` первой).
                "*" => crate::models::route_of(&m.id).is_none() && !is_claude_subscription(Some(&m.id)) && !bothub_unprefixed(m),
                "claude/*" => is_claude_subscription(Some(&m.id)) && m.source != "alias",
                // Claude через Cursor на шлюзе без шелла и MCP: группа `cursor/*` его не берёт (явно
                // названная модель цепочки остаётся — она добавляется как есть).
                "cursor/*" => crate::models::route_of(&m.id) == Some("cursor") && crate::models::family_of(&m.id) != "claude",
                g => g.strip_suffix("/*").is_some_and(|r| crate::models::route_of(&m.id) == Some(r) || (r == "other" && route(Some(&m.id)) == "other")),
            }
        };
        if entry == "*" || entry.ends_with("/*") {
            let mut ms: Vec<&ModelEntry> = models.iter().filter(|m| group(m) && !lacks_tools(&m.id, &[])).collect();
            // Своё семейство первым, внутри — новейшая модель (правило владельца «всегда последняя
            // модель»): `cursor/claude-4.5-sonnet` раньше `cursor/claude-4-sonnet`.
            ms.sort_by(|a, b| (crate::models::family_of(&a.id) != family).cmp(&(crate::models::family_of(&b.id) != family)).then_with(|| generation(&b.id).cmp(&generation(&a.id))));
            let mut taken = 0;
            for m in ms {
                if taken == GROUP_LIMIT {
                    break;
                }
                if !out.iter().any(|x| x == &m.id) {
                    push(&m.id, &mut out);
                    taken += 1;
                }
            }
        } else {
            push(entry, &mut out);
        }
    }
    out
}

/// Поколение модели по номерам в id: `claude-opus-5-5` → [5, 5], `claude-4.5-sonnet` → [4, 5],
/// `gpt-5` → [5]. Даты (`20241022`) и прочие длинные числа не считаются, как и размер модели
/// (`gpt-oss-120b`, `qwen3-235b-a22b`, `8x7b`): иначе `120b` обгоняет `gpt-6.2` как «версия 120».
pub fn generation(id: &str) -> Vec<u32> {
    let tail = id.rsplit('/').next().unwrap_or(id);
    tail.split(['-', '_', ':'])
        .filter(|seg| !is_size(seg))
        .flat_map(|seg| seg.split(|c: char| !c.is_ascii_digit()))
        .filter_map(|n| n.parse::<u32>().ok())
        .filter(|n| *n < 1000)
        .collect()
}

/// Часть id — размер модели: `120b`, `a22b`, `2.4t`, `8x7b`, `500m`.
fn is_size(seg: &str) -> bool {
    let s = seg.to_ascii_lowercase();
    let s = s.strip_prefix('a').unwrap_or(&s);
    let Some(num) = s.strip_suffix(['b', 't', 'm', 'k']) else { return false };
    let num = num.split_once('x').map_or(num, |(n, rest)| if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() { rest } else { num });
    !num.is_empty() && num.chars().all(|c| c.is_ascii_digit() || c == '.') && num.starts_with(|c: char| c.is_ascii_digit())
}

/// Сила модели для задач доски: 0 — слабая (Haiku, Grok, mini/nano/flash/lite, любой маршрут Cursor —
/// у агента там нет шелла и MCP), 2 — сильная (Opus, Fable), 1 — остальные.
pub fn strength(id: &str) -> u8 {
    if crate::models::route_of(id) == Some("cursor") {
        return 0;
    }
    let tail = id.rsplit('/').next().unwrap_or(id).to_ascii_lowercase();
    let words: Vec<&str> = tail.split(['-', '_', '.', ':']).collect();
    let has = |w: &[&str]| words.iter().any(|x| w.contains(x));
    if has(&["haiku", "grok", "mini", "nano", "flash", "lite", "small", "tiny"]) {
        0
    } else if has(&["opus", "fable"]) {
        2
    } else {
        1
    }
}

/// Запасная модель задачи не слабее своей: со своей не слабой — без слабых (своя слабая — любая).
pub fn strong_enough(candidate: &str, own: Option<&str>) -> bool {
    strength(candidate) >= own.map(strength).unwrap_or(2).min(1)
}

/// Следующая доступная модель цепочки: не текущая, не та, что сорвалась, доступная по [`Availability`].
pub fn pick(chain: &[String], current: Option<&str>, failed: Option<&str>, role: Role, av: &Availability) -> Option<String> {
    chain
        .iter()
        .filter(|m| Some(m.as_str()) != current && Some(m.as_str()) != failed)
        .find(|m| av.unavailable(Some(m), role).is_none())
        .cloned()
}

/// Повод касается текущей модели сессии: провайдер тот же (у «модель недоступна» — любой).
pub(super) fn affects(t: &FailoverTrigger, model: Option<&str>) -> bool {
    t.kind == "model_unavailable" || t.kind == CONTEXT_TOO_LARGE || route(model) == t.provider || (t.provider == "other" && route(model) == "other")
}

/// «Claude недоступен (лимит 95 % до 17:40)».
pub fn headline(t: &FailoverTrigger) -> String {
    if t.kind == CONTEXT_TOO_LARGE || t.kind == MODEL_LIMIT {
        return desk_claude::failover::upper_first(&t.reason);
    }
    let reason = match &t.until {
        Some(u) if !t.reason.contains(" до ") => format!("{} до {}", t.reason, hhmm(u)),
        _ => t.reason.clone(),
    };
    if model_scoped(t) {
        // Лимит одной модели (429, «учётки на остывании»): остальные модели провайдера доступны.
        return match t.provider.as_str() {
            "other" => format!("Модель недоступна ({reason})"),
            _ => format!("Модель недоступна у провайдера {} ({reason})", t.label),
        };
    }
    let who = if t.provider == "other" { "Модель".to_string() } else { t.label.clone() };
    format!("{who} недоступен ({reason})")
}

/// Повод остужает одну модель, а не весь провайдер: 429 и «учётки модели на остывании» у всех,
/// кроме подписки Claude (её лимит — на всю учётку), и отказ модели (`model_limit`).
pub(super) fn model_scoped(t: &FailoverTrigger) -> bool {
    t.kind == MODEL_LIMIT || (t.kind == "rate_limit" && t.provider != "claude")
}
