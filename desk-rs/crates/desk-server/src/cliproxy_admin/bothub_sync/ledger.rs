//! Итог сверки и учёт панели (`bothub-models-sync.json`).

use super::*;

/// Модели изображений в одной сверке: было, стало, что добавлено и убрано.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageReport {
    /// Модели изображений у провайдера до сверки.
    #[serde(default)]
    pub before: Vec<String>,
    /// После сверки (при пробном прогоне — какими стали бы).
    #[serde(default)]
    pub models: Vec<String>,
    /// Сколько моделей изображений у Bothub.
    #[serde(default)]
    pub upstream: usize,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub limit: usize,
    #[serde(default)]
    pub added: Vec<String>,
    #[serde(default)]
    pub removed: Vec<String>,
    #[serde(default)]
    pub over_limit: Vec<String>,
    #[serde(default)]
    pub rejected: Vec<String>,
    /// Модели изображений по каталогу, у которых в конфиге не было `image: true` (флаг стёр
    /// старый редактор или прежняя сборка панели) — флаг возвращён, лимит чата они не занимают.
    #[serde(default)]
    pub flagged: Vec<String>,
    /// Каталог Bothub недоступен — модели изображений не менялись.
    #[serde(default)]
    pub error: Option<String>,
}

/// Одна сверка — что было и что сделано.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub at: String,
    /// `start`, `schedule`, `manual`.
    pub trigger: String,
    pub ok: bool,
    /// Только посмотреть: CLIProxy и учёт не менялись.
    #[serde(default)]
    pub dry: bool,
    #[serde(default)]
    pub error: Option<String>,
    /// Сколько моделей отдал Bothub.
    #[serde(default)]
    pub upstream: usize,
    /// Моделей чата у провайдера после сверки (модели изображений — в `images`).
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub limit: usize,
    #[serde(default)]
    pub added: Vec<String>,
    #[serde(default)]
    pub removed: Vec<String>,
    /// Свежие и сильные, но не поместились в лимит.
    #[serde(default)]
    pub over_limit: Vec<String>,
    /// Ручные модели, которые правило уже не взяло бы (слабые или старое поколение): удалить их
    /// может только владелец.
    #[serde(default)]
    pub stale_manual: Vec<String>,
    /// Автодобавленные, которые владелец удалил: больше не добавляются.
    #[serde(default)]
    pub rejected: Vec<String>,
    /// Весь список Bothub — только при пробном прогоне.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub upstream_models: Vec<String>,
    /// Модели изображений — отдельный список со своим лимитом.
    #[serde(default)]
    pub images: ImageReport,
    /// У провайдера не было префикса `bothub` — модели шли в список без `bothub/` и без подписи
    /// Bothub (смешивались с учётками CLIProxy); префикс возвращён (при `dry` — был бы возвращён).
    #[serde(default)]
    pub prefix_fixed: bool,
}

/// Учёт панели: какие модели она добавила сама, и последняя сверка.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ledger {
    #[serde(default)]
    pub auto: Vec<String>,
    /// Отклонённые владельцем: панель их добавляла, владелец удалил — больше не добавляем.
    #[serde(default)]
    pub rejected: Vec<String>,
    /// Модели изображений, добавленные панелью.
    #[serde(default)]
    pub image_auto: Vec<String>,
    /// Модели изображений, которые владелец удалил.
    #[serde(default)]
    pub image_rejected: Vec<String>,
    /// Модели изображений уже сверялись с каталогом (до первой сверки стоящие у провайдера модели
    /// изображений с alias = имени из каталога Bothub считаются своими — их дописали до этой сборки).
    #[serde(default)]
    pub image_synced: bool,
    #[serde(default)]
    pub last: Option<Report>,
}

pub(super) fn ledger_path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

pub fn load(data_dir: &Path) -> Ledger {
    std::fs::read_to_string(ledger_path(data_dir)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub(super) fn save(data_dir: &Path, l: &Ledger) {
    let path = ledger_path(data_dir);
    if let Err(e) = crate::util::write_json_pretty(&path, l) {
        tracing::error!("Учёт моделей Bothub не записан в {}: {e}", path.display());
    }
}
