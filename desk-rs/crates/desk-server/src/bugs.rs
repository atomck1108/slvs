//! Реестр багов в Markdown (`| # | Дата | Что сломано | Где | Кто нашёл | Статус | Коммит |`) — порт `bugs.ts`.

use std::path::Path;

use once_cell::sync::Lazy;
use regex::Regex;

use crate::types::{BugEntry, Stage};

pub fn parse_bugs(text: &str) -> Vec<BugEntry> {
    static ROW: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\|\s*\d+\s*\|").unwrap());
    let mut bugs = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !ROW.is_match(line) {
            continue;
        }
        let inner = line.strip_prefix('|').unwrap_or(line);
        let inner = inner.trim_end();
        let inner = inner.strip_suffix('|').unwrap_or(inner);
        let cells: Vec<String> = inner.split('|').map(|c| c.trim().to_string()).collect();
        if cells.len() < 7 {
            continue;
        }
        // Лишние «|» внутри текста склеиваем обратно в описание.
        let extra = cells.len() - 7;
        let title = cells[2..3 + extra].join(" | ");
        let rest = &cells[3 + extra..];
        bugs.push(BugEntry {
            number: cells[0].parse().unwrap_or(0),
            date: cells[1].clone(),
            title,
            where_: rest[0].clone(),
            found_by: rest[1].clone(),
            status: rest[2].clone(),
            commit: rest[3].clone(),
        });
    }
    bugs
}

pub fn read_bugs(file: &str) -> anyhow::Result<Vec<BugEntry>> {
    if !Path::new(file).exists() {
        return Ok(vec![]);
    }
    Ok(parse_bugs(&std::fs::read_to_string(file)?))
}

/// Стадия по статусу бага: «новый», «в работе», «исправлен (…)», «не баг», «отложен».
pub fn bug_stage(status: &str) -> Stage {
    let s = status.to_lowercase();
    static PARTIAL: Lazy<Regex> = Lazy::new(|| Regex::new("частично|в коде|ждёт|нужен запуск").unwrap());
    if s.starts_with("новый") || s.starts_with("отложен") {
        return Stage::New;
    }
    if s.starts_with("в работе") {
        return Stage::Dev;
    }
    if s.starts_with("подтверждён") && !s.contains("исправлен") {
        return Stage::New;
    }
    if PARTIAL.is_match(&s) {
        return Stage::Test;
    }
    if s.contains("исправлен") || s.starts_with("не баг") {
        return Stage::Done;
    }
    Stage::New
}

/// Короткая подпись статуса: до первой скобки или двоеточия.
pub fn bug_status_label(status: &str) -> String {
    let head = status.split(['(', ':', ';']).next().unwrap_or("").trim();
    if head.is_empty() { status.to_string() } else { head.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_table_with_pipes_in_title() {
        let md = "| # | Дата | Что сломано | Где | Кто нашёл | Статус | Коммит |\n|---|---|---|---|---|---|---|\n| 1 | 2026-10-01 | Падает | вход | api/a.ts | Иван | исправлен (abc) | abc |\n| 2 | 2026-10-02 | Кнопка | web | Иван | новый | |\n";
        let bugs = parse_bugs(md);
        assert_eq!(bugs.len(), 2);
        assert_eq!(bugs[0].title, "Падает | вход");
        assert_eq!(bugs[0].where_, "api/a.ts");
        assert_eq!(bugs[0].commit, "abc");
        assert_eq!(bugs[1].commit, "");
        assert_eq!(bug_stage(&bugs[0].status), Stage::Done);
        assert_eq!(bug_stage("в работе"), Stage::Dev);
        assert_eq!(bug_stage("исправлен, ждёт проверки"), Stage::Test);
        assert_eq!(bug_status_label("исправлен (abc)"), "исправлен");
    }
}
