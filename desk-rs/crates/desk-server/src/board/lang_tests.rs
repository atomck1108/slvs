//! Язык записок: старые русские заголовки читаются как английские, «О хозяине» остаётся.

use crate::board::memory;

#[test]
fn legacy_russian_headings_read_as_english() {
    // Записки до перехода: русские заголовки становятся английскими, «О хозяине» остаётся.
    let old = "# Состояние\n\n## Цель и задачи владельца\nВыпустить 1.0\n\n## Журнал доски\n- 04.12 #1 в Done\n\n## О хозяине\n- держит черепаху\n";
    let secs = memory::parse(old);
    let heads: Vec<&str> = secs.iter().map(|(h, _)| h.as_str()).collect();
    assert_eq!(heads, ["Owner's goal and tasks", memory::JOURNAL, "О хозяине"]);
    let text = memory::render(&secs);
    assert!(text.contains("## Owner's goal and tasks\nВыпустить 1.0") && text.contains("## О хозяине\n- держит черепаху"), "{text}");
    assert!(!text.contains("Цель и задачи") && !text.contains("Журнал доски"), "{text}");
    // Ключи и прежние русские начала заголовков по-прежнему находят раздел.
    assert_eq!(memory::section_title("goal"), Some("Owner's goal and tasks"));
    assert_eq!(memory::section_title("цель"), Some("Owner's goal and tasks"));
    assert_eq!(memory::section_title("Решения"), Some("Decisions and agreements"));
    assert_eq!(memory::section_title("waiting"), Some("Waiting for"));
    // Раздел сборки («owner» — о хозяине) — не начало «Owner's goal and tasks».
    if let Some((key, _)) = crate::ext::NOTES {
        assert_eq!(memory::section_title(key), None);
    }
    assert_eq!(memory::section_title("Owner's goal"), Some("Owner's goal and tasks"));
}
