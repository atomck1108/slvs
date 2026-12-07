/// Уровни рассуждения, которые не берём: `-low`, `-none`, `-minimal`.
const WEAK_EFFORT: [&str; 3] = ["low", "none", "minimal"];
/// Маленькие модели — по отдельной части имени (между `-`, `.`, `_`): `gpt-5.4-mini-high`,
/// `gemini-3-flash`, `glm-5.3-flashx`; `minimax` и `repair` — не `mini` и не `air`.
const SMALL: [&str; 12] = ["mini", "nano", "flash", "flashx", "lite", "haiku", "small", "tiny", "micro", "air", "lightning", "nemo"];
/// Крупные серии: при лимите места сначала им, потом редким (`hy`, `nemotron`, `aion`…).
pub(super) const MAJOR_SERIES: [&str; 10] = ["gpt", "claude", "gemini", "grok", "qwen", "deepseek", "glm", "kimi", "mistral", "minimax"];
/// Маленькая открытая модель — размер в имени не больше стольких млрд параметров (`8b`, `32b`, `70b`).
const SMALL_PARAMS_B: f64 = 70.0;
/// Не модели для чата (картинки, видео, звук, эмбеддинги) — по отдельной части имени.
const NOT_CHAT: [&str; 41] = [
    "embed", "embedding", "embeddings", "tts", "whisper", "dall", "image", "imagen", "audio", "realtime", "transcribe", "moderation", "rerank", "reranker",
    "speech", "sora", "veo", "flux", "midjourney", "sdxl", "diffusion", "kandinsky", "recraft", "ideogram", "suno", "music", "video", "ocr", "minilm",
    "mpnet", "bge", "e5", "gte", "eleven", "hailuo", "seedance", "seedream", "wan", "kling", "lyria", "runway",
];
/// Слова серий открытых весов (дешёвый разговор — мини-чат компаньона): `qwen3`, `meta-llama-4`, `gpt-oss-120b`.
const OPEN_SERIES: [&str; 14] = ["qwen", "qwq", "deepseek", "glm", "kimi", "llama", "oss", "mistral", "mixtral", "ministral", "gemma", "minimax", "phi", "nemotron"];
/// Части id после `/`, которые не имя модели: `qwen3-235b/latest`, `yandexgpt/rc`.
const PATH_TAGS: [&str; 6] = ["latest", "rc", "beta", "alpha", "preview", "stable"];

/// Снимок по дате, а не номер версии: `0813`, `2512`, `20250929`.
fn is_date_tok(t: &str) -> bool {
    t.len() >= 4 && t.chars().all(|c| c.is_ascii_digit())
}

/// Разбор имени модели маршрута: `gpt-5.6-sol-xhigh-fast`, `cursor-grok-4.6-high`, `kimi-k3-max`,
/// `qwen3.8-max-prime`.
#[derive(Debug, PartialEq)]
pub(super) struct ModelName {
    /// Серия — части имени до первой с цифрой, без `cursor-`: `gpt`, `grok`, `muse-spark`; если цифра
    /// уже в первой части — её буквы до цифры (`qwen3.8` → `qwen`, `hy4` → `hy`).
    pub(super) series: String,
    /// Поколение — первое число с точками: `5.6` → [5, 6], `k3` → [3]. Нет чисел — пусто.
    pub(super) generation: Vec<u32>,
    /// Сила уровня: `max` 5, `xhigh`/`extra-high` 4, `high` 3, `medium` и без уровня 2, слабые 0.
    pub(super) effort: u8,
    pub(super) weak: bool,
    pub(super) small: bool,
    pub(super) fast: bool,
    pub(super) not_chat: bool,
    /// Имя без снимков по дате (`-0813`, `-20250929`), если они были: `deepseek-v4-pro-0813` → `deepseek-v4-pro`.
    pub(super) undated: Option<String>,
    /// Метка после `:` (`nemotron-3.5:free`, `bge-m3:8481…`): имя без неё и сама метка.
    pub(super) tag: Option<(String, String)>,
}

/// Размер в млрд параметров по части имени: `32b` → 32, `5b` → 5; `a95b` (активные) и `2.4t` — нет.
fn params_b(tok: &str) -> Option<f64> {
    let n = tok.strip_suffix('b')?;
    n.starts_with(|c: char| c.is_ascii_digit()).then(|| n.parse::<f64>().ok()).flatten()
}

/// Номер версии для сравнения: основная часть — целое, дробные — как десятичные знаки (`4.20` —
/// это 4.2: `4.20` < `4.3` < `4.7`). Дробная часть хранится четырьмя знаками: `4.7` → [4, 7000].
pub(super) fn version(num: &str) -> Vec<u32> {
    let mut parts = num.split('.').filter(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()));
    let Some(major) = parts.next().and_then(|x| x.parse::<u32>().ok()) else { return Vec::new() };
    std::iter::once(major).chain(parts.map(|x| format!("{:0<4}", &x[..x.len().min(4)]).parse::<u32>().unwrap_or(0))).collect()
}

pub(super) fn parse_name(tail: &str) -> ModelName {
    let (tail, tag) = match tail.split_once(':') {
        Some((base, tag)) => (base, Some((base.to_string(), tag.to_string()))),
        None => (tail, None),
    };
    // `openai/gpt-5` → `gpt-5`; `qwen3-235b/latest` → `qwen3-235b`.
    let tail = tail.rsplit('/').find(|s| !s.is_empty() && !PATH_TAGS.contains(s)).unwrap_or(tail);
    let marks: Vec<&str> = tail.split(['-', '.', '_']).filter(|t| !t.is_empty()).collect();
    let mut toks: Vec<&str> = tail.split('-').filter(|t| !t.is_empty()).collect();
    if toks.first() == Some(&"cursor") {
        toks.remove(0);
    }
    let fast = toks.len() > 1 && toks.last() == Some(&"fast");
    if fast {
        toks.pop();
    }
    let n = toks.len();
    let (effort, cut) = if n > 2 && toks[n - 2] == "extra" && toks[n - 1] == "high" {
        (4, 2)
    } else {
        match toks.last().copied().filter(|_| n > 1) {
            Some("max") => (5, 1),
            Some("xhigh") => (4, 1),
            Some("high") => (3, 1),
            Some("medium") => (2, 1),
            Some(t) if WEAK_EFFORT.contains(&t) => (0, 1),
            _ => (2, 0),
        }
    };
    let name = &toks[..n - cut];
    let first_num = name.iter().position(|t| t.chars().any(|c| c.is_ascii_digit()) && !is_date_tok(t));
    let digits_from = |t: &str| t.find(|c: char| c.is_ascii_digit()).unwrap_or(0);
    let words = |toks: &[&str]| toks.iter().filter(|t| !is_date_tok(t)).copied().collect::<Vec<_>>().join("-");
    let series = match first_num {
        Some(0) => name[0][..digits_from(name[0])].to_string(),
        Some(i) => words(&name[..i]),
        None => words(name),
    };
    let generation = first_num
        .map(|i| {
            let t = name[i];
            let num: String = t[digits_from(t)..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            version(&num)
        })
        .unwrap_or_default();
    let is_date = |(i, t): &(usize, &&str)| Some(*i) != first_num && is_date_tok(t);
    let undated = name.iter().enumerate().any(|it| is_date(&it)).then(|| {
        let kept: Vec<&str> = toks.iter().enumerate().filter(|it| !(it.0 < name.len() && is_date(it))).map(|(_, t)| *t).collect();
        let mut s = kept.join("-");
        if tail.starts_with("cursor-") {
            s = format!("cursor-{s}");
        }
        if fast {
            s.push_str("-fast");
        }
        s
    });
    ModelName {
        series,
        generation,
        effort,
        weak: effort == 0,
        small: marks.iter().any(|t| SMALL.contains(t) || params_b(t).is_some_and(|b| b <= SMALL_PARAMS_B)),
        fast,
        not_chat: marks.iter().any(|t| NOT_CHAT.contains(t)),
        undated,
        tag,
    }
}

/// Открытая модель для разговора: `Some(маленькая)`; закрытая или не для чата (картинки, эмбеддинги) — `None`.
pub fn open_chat(id: &str) -> Option<bool> {
    let n = parse_name(&id.to_ascii_lowercase());
    (!n.not_chat && n.series.split('-').any(|w| OPEN_SERIES.contains(&w))).then_some(n.small)
}

/// Открытые модели для дешёвого разговора: сначала маленькие (`flash`, `air`, `8b`…), затем остальные;
/// внутри — порядок списка.
pub fn pick_open(ids: &[String]) -> Vec<String> {
    let mut v: Vec<(bool, &String)> = ids.iter().filter_map(|id| open_chat(id).map(|small| (small, id))).collect();
    v.sort_by_key(|(small, _)| !*small);
    v.into_iter().map(|(_, id)| id.clone()).collect()
}
