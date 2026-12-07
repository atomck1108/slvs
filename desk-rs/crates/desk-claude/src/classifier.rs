//! Отказы авто-режима Claude Code из-за недоступного классификатора.
//!
//! В режиме `auto` CLI перед вызовом инструмента спрашивает модель-классификатор (модель Claude; у нас —
//! через CLIProxy). Если она не ответила, CLI отказывает сам, до `can_use_tool`, и пишет модели «подождите
//! и попробуйте снова». Когда классификатор лежит долго (учётка Claude в прокси на паузе или в лимите),
//! модель повторяет тот же вызов снова и снова. Сессия узнаёт такой отказ по тексту и переходит на
//! обычный режим разрешений (см. `DeskSession::on_classifier_outage`).

/// Отказ — не оценка безопасности, а недоступность классификатора авто-режима.
pub fn is_outage(text: &str) -> bool {
    let t = text.to_lowercase();
    let classifier = t.contains("auto mode") || t.contains("safety classifier") || t.contains("the classifier");
    let unavailable = t.contains("temporarily unavailable")
        || t.contains("cannot determine the safety")
        || t.contains("gave no verdict")
        || t.contains("could not evaluate")
        || t.contains("was unavailable");
    classifier && unavailable
}

/// Служебная записка модели: один раз за сбой, вместо слепых повторов.
pub const MODEL_NOTE: &str = "[S.L.V.S., служебная записка] Классификатор авто-режима Claude Code сейчас недоступен, \
поэтому отказ выше — не оценка безопасности. Панель переключила сессию в обычный режим разрешений: \
повтори отказанный вызов один раз — его проверят правила проекта или спросят пользователя. \
Если вызов снова отклонён, не повторяй его вслепую: продолжай другую работу или спроси пользователя.";

/// Заметка в чате для владельца.
pub const NOTICE: &str = "Классификатор авто-режима Claude Code недоступен, и CLI отказывал в вызовах инструментов. \
Классификатор всегда спрашивает Claude по подписке — даже в сессии на другой модели (BotHub, Cursor, GPT), — а подписка \
сейчас не отвечает: скорее всего, остановлена на пороге лимита (95 %) или учётки Claude в CLIProxy выключены. Сессия переключена в режим «Спрашивать»: безопасные команды проекта пройдут по правилам \
панели, остальное — карточкой. Вернуть «Авто» можно в выборе режима.";

/// Записка модели после молчаливого отказа проверки безопасности CLI (`decision_reason_type: "safetyCheck"`)
/// в авто-режиме (см. `DeskSession::on_safety_check`).
pub const SAFETY_MODEL_NOTE: &str = "[S.L.V.S., служебная записка] Отказ выше дала встроенная проверка безопасности Claude Code: \
в авто-режиме она не может спросить пользователя и отклоняет такие вызовы без вопроса. Панель перевела сессию в обычный \
режим разрешений. Если пользователь сам прямо попросил именно это действие (например, удалить этот файл или папку), \
повтори отклонённый вызов один раз без изменений — пользователь получит одну карточку подтверждения и решит сам. \
Если не просил — не повторяй и объясни, что хотел сделать. Не обходи проверку другой командой.";

/// Заметка в чате для владельца: почему сейчас придёт карточка.
pub fn safety_notice(reason: &str) -> String {
    let why = reason.trim();
    let why = if why.is_empty() { String::new() } else { format!(" ({why})") };
    format!(
        "Встроенная проверка безопасности Claude Code отклонила вызов{why}: в режиме «Авто» она не спрашивает, а просто отказывает. \
Сессия временно в режиме «Спрашивать» — если просьба была ваша, придёт одна карточка подтверждения; после решения сессия вернётся в «Авто»."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_outage_texts() {
        for t in [
            "claude-opus-5 is temporarily unavailable (timed out), so auto mode cannot determine the safety of Bash right now. Wait a moment and then try this action again.",
            "The safety classifier is temporarily unavailable right now. Wait a moment and then try this action again.",
            "Auto mode gave no verdict. This is a transient failure of the check, not a judgment about the action",
            "the request did not run; tell the user that auto mode could not evaluate it",
        ] {
            assert!(is_outage(t), "сбой классификатора: {t}");
        }
    }

    #[test]
    fn ignores_real_denials() {
        for t in [
            "Пользователь отклонил это действие.",
            "Auto mode blocked this action: Git Destructive — force-push to main",
            "Permission to use Bash has been denied.",
            "Service temporarily unavailable",
        ] {
            assert!(!is_outage(t), "обычный отказ: {t}");
        }
    }
}
