use super::*;

// ---------- пути ----------

fn has_glob(p: &str) -> bool {
    p.contains(['*', '?', '['])
}

fn clean_path(p: &str) -> Option<String> {
    let p = p.trim().trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '«' | '»' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';'));
    let p = p.trim_end_matches(['.', ':', '!', '?']).trim_start_matches("./").trim();
    let p = if has_glob(p) { p } else { p.trim_end_matches('/') };
    // `=` и `$` — присваивание переменной окружения (`RUSTUP_HOME=/home/…`, `PATH=…:$PATH`), не файл:
    // иначе все задачи с одинаковой строкой окружения в описании «пересекаются» и идут по одной.
    let bad = p.is_empty() || p.len() > 200 || p.starts_with('/') || p.contains("://") || p.starts_with("..") || p.contains(' ') || p.contains(['=', '$']);
    (!bad).then(|| p.to_string())
}

/// Похоже на путь файла: есть `/` (не дробь и не дата) или расширение `имя.ext`.
fn looks_like_path(p: &str) -> bool {
    if has_glob(p) {
        return true;
    }
    let ext = p.rsplit_once('.').map(|(name, e)| !name.is_empty() && !name.ends_with('.') && (1..=5).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) && e.chars().any(|c| c.is_ascii_alphabetic()));
    let slash = p.contains('/') && p.split('/').filter(|s| !s.is_empty()).count() >= 2 && p.chars().any(|c| c.is_ascii_alphabetic());
    (slash || ext == Some(true)) && p.is_ascii()
}

/// Пути и шаблоны, упомянутые в тексте (описание задачи).
pub fn paths_in_text(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '«' | '»' | '"' | '`')) {
        if let Some(p) = clean_path(raw).filter(|p| looks_like_path(p)) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
        if out.len() >= MAX_PATHS {
            break;
        }
    }
    out
}

/// `touches` из аргумента: массив строк или строка через запятую.
pub fn parse_touches(v: &Value) -> Vec<String> {
    let items: Vec<String> = match v {
        Value::Array(a) => a.iter().filter_map(Value::as_str).map(String::from).collect(),
        Value::String(s) => s.split([',', '\n']).map(String::from).collect(),
        _ => vec![],
    };
    let mut out: Vec<String> = Vec::new();
    for p in items.iter().filter_map(|p| clean_path(p)) {
        if !out.contains(&p) && out.len() < MAX_PATHS {
            out.push(p);
        }
    }
    out
}

/// Строка «touches: a, b» (или «Файлы: …») в ответе Planning.
pub fn touches_from_report(report: &str) -> Vec<String> {
    for line in report.lines().rev() {
        let l = line.trim().trim_start_matches(['-', '*', '#', '>', ' ', '_']);
        let lower = l.to_lowercase();
        for key in ["touches:", "файлы:", "затронет:", "затрагивает:"] {
            if lower.starts_with(key) {
                let rest: String = l.chars().skip(key.chars().count()).collect();
                let rest = rest.trim_matches(['*', '_', ' ', '[', ']']);
                return parse_touches(&Value::String(rest.replace(['`', '"'], "")));
            }
        }
    }
    vec![]
}

/// Что задача правда держит: настоящий дифф ветки и объявленные `touches` (без догадок по описанию).
pub(super) fn held(t: &Task) -> Vec<String> {
    let mut out: Vec<String> = t.sched.touched.clone();
    for p in &t.sched.touches {
        if !out.contains(p) {
            out.push(p.clone());
        }
    }
    out
}

/// Оценка путей задачи: план и настоящий дифф; если их нет — пути из описания.
pub fn estimate(t: &Task) -> Vec<String> {
    let out = held(t);
    if out.is_empty() {
        paths_in_text(&format!("{}\n{}", t.title, t.description))
    } else {
        out
    }
}

// ---------- пересечения ----------

/// Что задача трогает в репозитории: файлы, шаблоны без совпадений и папки.
#[derive(Debug, Default)]
struct Footprint {
    files: BTreeSet<String>,
    globs: Vec<(String, regex::Regex)>,
    dirs: BTreeSet<String>,
}

fn parent(p: &str) -> Option<String> {
    p.rsplit_once('/').map(|(d, _)| d.to_string()).filter(|d| !d.is_empty())
}

/// Папка до первого шаблона: `src/board/*.rs` → `src/board`.
fn static_dir(glob: &str) -> Option<String> {
    let parts: Vec<&str> = glob.split('/').take_while(|s| !has_glob(s)).collect();
    let d = parts.join("/");
    (!d.is_empty() && d != glob).then_some(d)
}

/// Документация (`*.md`) очередь не держит: правки в ней почти не конфликтуют, а конфликт решается
/// при слиянии за минуту — задача не должна ждать другую 20 минут из-за общего README.
fn is_doc(p: &str) -> bool {
    p.to_ascii_lowercase().ends_with(".md")
}

/// Путь без шаблона опирается на репозиторий: есть такой файл или папка, или одна из папок над ним
/// (новый файл, новая папка); голое имя (`Composer.tsx`) — есть файл с таким именем. Остальное —
/// слова из описания («edit/delete», «Manjaro/Arch», «planning/review/gates»), они не держат
/// очередь. Без списка файлов (`files` пуст) не судим — держим всё.
fn grounded(p: &str, files: &[String]) -> bool {
    if files.is_empty() {
        return true;
    }
    if !p.contains('/') {
        let tail = format!("/{p}");
        return files.iter().any(|x| x == p || x.ends_with(&tail));
    }
    let dirs: Vec<String> = std::iter::successors(Some(p.to_string()), |d| parent(d)).map(|d| format!("{d}/")).collect();
    files.iter().any(|x| x == p || dirs.iter().any(|d| x.starts_with(d.as_str())))
}

fn footprint(paths: &[String], files: &[String], strict: Strictness) -> Footprint {
    let mut f = Footprint::default();
    for p in paths.iter().filter(|p| !is_doc(p)) {
        if !has_glob(p) && !grounded(p, files) {
            continue;
        }
        if !has_glob(p) && !p.contains('/') && !files.is_empty() && !files.iter().any(|x| x == p) {
            // Голое имя файла из описания — все файлы с этим именем.
            let tail = format!("/{p}");
            f.files.extend(files.iter().filter(|x| x.ends_with(&tail)).cloned());
            continue;
        }
        if has_glob(p) {
            if let Some(re) = super::quality::glob_regex(p) {
                f.files.extend(files.iter().filter(|x| re.is_match(x)).cloned());
                f.globs.push((p.clone(), re));
            }
            if strict == Strictness::Dir {
                f.dirs.extend(static_dir(p));
            }
            continue;
        }
        let dir = format!("{p}/");
        if files.iter().any(|x| x.starts_with(&dir)) {
            // Папка: всё внутри.
            if let Some(re) = super::quality::glob_regex(&dir) {
                f.files.extend(files.iter().filter(|x| re.is_match(x)).cloned());
                f.globs.push((dir, re));
            }
            if strict == Strictness::Dir {
                f.dirs.insert(p.clone());
            }
        } else {
            // Файл (в том числе новый, которого ещё нет).
            f.files.insert(p.clone());
        }
    }
    if strict == Strictness::Dir {
        f.dirs.extend(f.files.iter().filter_map(|x| parent(x)));
    }
    f
}

/// Общее у двух задач (до 3 путей); пусто — не пересекаются.
fn common(a: &Footprint, b: &Footprint, strict: Strictness) -> Vec<String> {
    let mut out: Vec<String> = a.files.intersection(&b.files).cloned().collect();
    for (x, y) in [(a, b), (b, a)] {
        for (g, re) in &x.globs {
            if y.files.iter().any(|f| re.is_match(f)) && !out.iter().any(|o| re.is_match(o)) {
                out.push(g.clone());
            }
        }
    }
    if strict == Strictness::Dir && out.is_empty() {
        out.extend(a.dirs.intersection(&b.dirs).map(|d| format!("{d}/")));
    }
    out.truncate(3);
    out
}

/// Пересечение путей двух задач по списку файлов репозитория (`files`); пусто — нет.
pub fn overlap(a: &[String], b: &[String], files: &[String], strict: Strictness) -> Vec<String> {
    if a.is_empty() || b.is_empty() {
        return vec![];
    }
    common(&footprint(a, files, strict), &footprint(b, files, strict), strict)
}
