use std::collections::HashMap;
use std::path::Path;

use super::parse::{clip_chars, pats};
use super::query::{find, header, is_test_path, loc, module_of, with_locked};
use super::*;

fn read_lines(root: &Path, rel: &str) -> Vec<String> {
    std::fs::read_to_string(root.join(rel)).map(|s| s.lines().map(String::from).collect()).unwrap_or_default()
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

fn word_at(line: &str, name: &str) -> bool {
    let b = line.as_bytes();
    line.match_indices(name).any(|(i, _)| (i == 0 || !is_ident(b[i - 1])) && b.get(i + name.len()).is_none_or(|&c| !is_ident(c)))
}

/// Вызов `name(`, `name::<`, `name!(` (у метода — и через точку; у функции `.name(` — чужой метод).
fn call_at(line: &str, name: &str, method: bool) -> bool {
    let b = line.as_bytes();
    line.match_indices(name).any(|(i, _)| {
        if i > 0 && is_ident(b[i - 1]) {
            return false;
        }
        if !method && i > 0 && b[i - 1] == b'.' {
            return false;
        }
        let rest = line[i + name.len()..].trim_start();
        rest.starts_with('(') || rest.starts_with("::<") || rest.starts_with("!(") || (rest.starts_with('<') && rest.contains(">("))
    })
}

/// `symbol_context`: определение, кто ссылается, что использует — в пределах `budget` токенов.
pub fn symbol_context(roots: &[Root], query: &str, budget: usize) -> String {
    let budget_chars = budget.clamp(300, 20_000) * CHARS_PER_TOKEN;
    // Под замками индекса — поиск, тело и «Использует»; файлы для ссылок читаются после.
    let found = with_locked(roots, |rs| {
        // Выдача отсортирована по рангу: точные совпадения (ранг 0–1) — в начале.
        let found = find(rs, query, None);
        let hits = &found[..found.partition_point(|h| h.rank <= 1)];
        let Some(h) = hits.first() else {
            if found.is_empty() {
                return Err(format!("«{query}» в индексе не найден. Попробуй find_symbol с частью имени."));
            }
            let names: Vec<String> = found.iter().take(8).map(|h| format!("{} ({})", h.sym.qual(), loc(rs, h))).collect();
            return Err(format!("Точного «{query}» нет. Похожие: {}", names.join(", ")));
        };
        let (_, idx) = &rs[h.root];
        let mut out = header(rs);
        out.push_str(&format!("{} {} — {}\n", h.sym.kind, h.sym.qual(), loc(rs, h)));
        if hits.len() > 1 {
            let more: Vec<String> = hits.iter().skip(1).take(6).map(|o| format!("{} {}", o.sym.qual(), loc(rs, o))).collect();
            out.push_str(&format!("Ещё определения ({}): {}\n", hits.len() - 1, more.join("; ")));
        }
        // Тело — до 55 % бюджета.
        let lines = read_lines(&idx.root, &h.file);
        let (a, b) = (h.sym.line as usize - 1, (h.sym.end as usize).min(lines.len()));
        let body_cap = budget_chars * 55 / 100;
        let mut body = String::new();
        let mut shown = a;
        for l in lines.iter().take(b).skip(a) {
            if body.len() + l.len() + 1 > body_cap {
                break;
            }
            body.push_str(l);
            body.push('\n');
            shown += 1;
        }
        out.push_str("```\n");
        out.push_str(&body);
        if shown < b {
            out.push_str(&format!("… ещё {} строк: {}:{}-{}\n", b - shown, h.file, shown + 1, b));
        }
        out.push_str("```\n");
        // Что использует тело: вызовы и типы, которые есть в индексе, — до 15 %.
        let uses_cap = budget_chars * 15 / 100;
        let mut defs: HashMap<&str, Vec<(usize, &str, &Sym)>> = HashMap::new();
        for (ri, (_, ridx)) in rs.iter().enumerate() {
            for (f, s) in ridx.iter() {
                if !matches!(s.kind, "const" | "var" | "signal" | "mod" | "impl") {
                    defs.entry(s.name.as_str()).or_default().push((ri, f, s));
                }
            }
        }
        let body_text = lines.get(a + 1..b).unwrap_or_default().join("\n");
        let mut uses: Vec<String> = vec![];
        let mut uses_out = String::new();
        let name = h.sym.name.as_str();
        let mut seen_names: Vec<&str> = vec![name];
        for m in pats().word.find_iter(&body_text) {
            let w = m.as_str();
            if seen_names.contains(&w) || w.len() < 3 {
                continue;
            }
            let rest = body_text[m.end()..].trim_start();
            let call = rest.starts_with('(') || rest.starts_with("::<") || rest.starts_with("!(");
            let ty = w.starts_with(|c: char| c.is_ascii_uppercase()) && !call;
            if !call && !ty {
                continue; // переменные и поля — не символы индекса
            }
            let dotted = m.start() > 0 && body_text.as_bytes()[m.start() - 1] == b'.';
            let Some(all) = defs.get(w) else { continue };
            if (dotted && all.len() > 1) || all.len() > 3 {
                continue; // `.is_empty()` и прочие частые имена — шум
            }
            let d: Vec<_> = all.iter().filter(|(_, _, s)| s.callable() == call).copied().collect();
            if d.is_empty() {
                continue;
            }
            // Тот же файл — почти наверняка он.
            let d = match d.iter().find(|(ri, f, _)| *ri == h.root && *f == h.file) {
                Some(x) => vec![*x],
                None => d,
            };
            seen_names.push(w);
            let entry = if d.len() == 1 {
                let (ri, f, s) = d[0];
                let prefix = if rs.len() > 1 { format!("{}:", rs[ri].0) } else { String::new() };
                format!("{} ({prefix}{f}:{})", s.qual(), s.line)
            } else {
                format!("{w} ({} опр.)", d.len())
            };
            uses.push(entry);
        }
        if !uses.is_empty() {
            uses_out.push_str("Использует: ");
            let mut used = 0;
            let mut n = 0;
            for u in &uses {
                if used + u.len() > uses_cap {
                    break;
                }
                uses_out.push_str(if n == 0 { "" } else { ", " });
                uses_out.push_str(u);
                used += u.len() + 2;
                n += 1;
            }
            if n < uses.len() {
                uses_out.push_str(&format!(" … ещё {}", uses.len() - n));
            }
            uses_out.push('\n');
        }
        // Файлы корней для поиска ссылок: разбор общий (`Arc`), содержимое читается без замков.
        let bases: Vec<(String, std::path::PathBuf)> = rs.iter().map(|(rname, ridx)| (if rs.len() > 1 { format!("{rname}:") } else { String::new() }, ridx.root.clone())).collect();
        let files: Vec<(usize, String, std::sync::Arc<super::index::FileIdx>)> =
            rs.iter().enumerate().flat_map(|(ri, (_, ridx))| ridx.files.iter().map(move |(file, entry)| (ri, file.clone(), entry.idx.clone()))).collect();
        Ok((h.clone(), out, uses_out, bases, files))
    });
    let (h, mut out, uses_out, bases, files) = match found {
        Ok(x) => x,
        Err(msg) => return msg,
    };
    // Кто ссылается — до 30 % бюджета.
    let name = h.sym.name.as_str();
    let refs_cap = budget_chars * 30 / 100;
    let mut refs: Vec<(u8, bool, String)> = vec![];
    let mut total = 0usize;
    let mut weak = 0usize;
    // Квалификаторы, по которым ссылка точно на этот символ: модуль файла и родитель.
    let mut quals: Vec<String> = module_of(&h.file).iter().filter(|m| !m.is_empty()).map(|m| format!("{m}::{name}")).collect();
    if let Some(p) = &h.sym.parent {
        quals.push(format!("{p}::{name}"));
        quals.push(format!("{p}.{name}"));
    }
    let callable = h.sym.callable();
    // В GDScript и Python функция файла — метод скрипта/класса: её зовут через точку.
    let method = callable && (h.sym.parent.is_some() || Lang::of(&h.file).is_some_and(Lang::indent_based));
    for (ri, file, fidx) in &files {
        let (ri, (prefix, root)) = (*ri, &bases[*ri]);
        let Ok(src) = std::fs::read_to_string(root.join(file)) else { continue };
        if !src.contains(name) {
            continue;
        }
        let mut seen: Vec<u32> = vec![];
        // В файле есть свой символ с тем же именем — неквалифицированные вызовы там к нему.
        let same_file = ri == h.root && *file == h.file;
        let hash_comment = Lang::of(file).is_some_and(Lang::indent_based);
        let own_homonym = !same_file && fidx.syms.iter().any(|s| s.name == name);
        for (n, l) in src.lines().enumerate() {
            let ln = n as u32 + 1;
            if same_file && ln >= h.sym.line && ln <= h.sym.end {
                continue;
            }
            let t = l.trim_start();
            let comment = t.starts_with("//") || t.starts_with("/*") || t.starts_with("* ") || (t.starts_with('#') && hash_comment);
            if comment || !word_at(l, name) {
                continue;
            }
            // Сила ссылки: 0 — с квалификатором или из того же файла, 1 — вызов, 2 — прочее
            // (у функции «прочее» — однофамильцы и упоминания: только в счёт).
            let score = if quals.iter().any(|q| l.contains(q.as_str())) || same_file {
                0
            } else if call_at(l, name, method) {
                1
            } else {
                2
            };
            let homonym_def = own_homonym && fidx.syms.iter().any(|s| s.name == name && s.line == ln);
            if (callable && score == 2) || homonym_def || (own_homonym && score == 1) {
                weak += 1;
                continue;
            }
            // Объемлющая функция; одна строка на функцию.
            let encl = fidx.syms.iter().filter(|s| s.callable() && s.line <= ln && ln <= s.end).min_by_key(|s| s.end - s.line);
            let key = encl.map(|s| s.line).unwrap_or(0);
            total += 1;
            if key != 0 && seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let who = encl.map(|s| format!(" в {}", s.qual())).unwrap_or_default();
            refs.push((score, is_test_path(file), format!("- {prefix}{file}:{ln}{who}: {}\n", clip_chars(t.trim_end(), 110))));
        }
    }
    refs.sort_by_key(|(s, t, _)| (*t, *s));
    let weak = if weak > 0 { format!("; ещё {weak} строк с тем же словом — не вызовы или однофамильцы") } else { String::new() };
    out.push_str(&format!("Ссылки ({total}, по одной на функцию{weak}):\n"));
    let mut used = 0;
    let mut listed = 0;
    for (_, _, r) in &refs {
        if used + r.len() > refs_cap {
            break;
        }
        out.push_str(r);
        used += r.len();
        listed += 1;
    }
    if listed < refs.len() {
        out.push_str(&format!("… ещё {} мест (Grep -n \"{name}\")\n", refs.len() - listed));
    }
    if refs.is_empty() {
        out.push_str("- нет\n");
    }
    out.push_str(&uses_out);
    out
}
