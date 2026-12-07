//! Нативное поле ввода чата: `GtkTextView` поверх страницы (Linux).
//!
//! В WebKitGTK весь JS, раскладка и отрисовка страницы идут в одном главном потоке WebProcess: длинный
//! рендер, стрим, GC или нагрузка на ПК задерживали нажатия в `<textarea>` на сотни миллисекунд. Здесь поле
//! ввода — виджет GTK процесса окна в `gtk::Overlay` над WebView: печать, стирание, IME и раскладки
//! обрабатывает и рисует сам GTK, страница в этом не участвует.
//!
//! Страница (`web/src/nativeComposer.ts`) кладёт под поле свой `<textarea>` как место (рамка, подсказка,
//! кнопки — её) и командой окна `composer` сообщает прямоугольник места, стиль текста и флаги. Поле
//! отдаёт странице события `window.__slvsNative({id, t, …})`: пусто/не пусто, отправка (Enter), высота
//! по тексту, фокус, щелчок (закрыть меню страницы), вставка файлов или картинки, брошенные файлы,
//! Ctrl+W, Escape и «печатают» (`typing` не чаще раза в 200 мс — пауза анимаций страницы, как у `<textarea>`).
//! `SLVS_NATIVE_COMPOSER=0` — без нативного поля (остаётся `<textarea>` страницы).
//!
//! Замер — `bench/wk_typing.py` (BENCH_APP): с `SLVS_INPUT_TRACE=<файл>` поле пишет «время кадра (мс от
//! эпохи) длина текста» после каждой отрисовки, где текст изменился.

use serde::Deserialize;
use serde_json::{json, Value};

#[cfg(target_os = "linux")]
mod imp;
mod pure;
#[cfg(test)]
mod tests;
mod types;

pub use pure::*;
pub use types::*;

#[cfg(target_os = "linux")]
pub use imp::install;

/// Нет нативного поля (не Linux) — страница остаётся со своим `<textarea>`.
#[cfg(not(target_os = "linux"))]
pub fn install(_window: &tauri::WebviewWindow, _app: tauri::AppHandle) {}

/// Команда страницы `composer`: `false` — нативного поля здесь нет (другое окно, не Linux).
#[tauri::command]
pub fn composer(window: tauri::WebviewWindow, op: Op) -> Result<Value, String> {
    #[cfg(target_os = "linux")]
    {
        imp::command(window, op)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (window, op);
        Ok(Value::Bool(false))
    }
}
