use super::*;

// ---------- robots.txt ----------

/// Разрешает ли robots.txt путь для `ROBOTS_TOKEN` (группа с нашим токеном, иначе `*`).
/// Самое длинное совпадение побеждает, при равенстве — Allow; `*` и `$` поддерживаются.
pub fn robots_allows(robots: &str, path: &str) -> bool {
    type Group = (Vec<String>, Vec<(bool, String)>);
    let mut groups: Vec<Group> = Vec::new();
    let mut last_was_agent = false;
    for line in robots.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once(':') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_string());
        match k.as_str() {
            "user-agent" => {
                if !last_was_agent || groups.is_empty() {
                    groups.push((Vec::new(), Vec::new()));
                }
                groups.last_mut().unwrap().0.push(v.to_ascii_lowercase());
                last_was_agent = true;
            }
            "allow" | "disallow" => {
                last_was_agent = false;
                if let Some(g) = groups.last_mut() {
                    if !v.is_empty() {
                        g.1.push((k == "allow", v));
                    }
                }
            }
            _ => last_was_agent = false,
        }
    }
    let ours = groups.iter().filter(|g| g.0.iter().any(|a| ROBOTS_TOKEN.contains(a.as_str()) && a != "*")).collect::<Vec<_>>();
    let rules: Vec<&(bool, String)> =
        if ours.is_empty() { groups.iter().filter(|g| g.0.iter().any(|a| a == "*")).flat_map(|g| g.1.iter()).collect() } else { ours.into_iter().flat_map(|g| g.1.iter()).collect() };
    let mut best: Option<(usize, bool)> = None;
    for (allow, pat) in rules {
        if robots_match(pat, path) {
            let len = pat.len();
            if best.is_none_or(|(l, a)| len > l || (len == l && *allow && !a)) {
                best = Some((len, *allow));
            }
        }
    }
    best.is_none_or(|(_, a)| a)
}

fn robots_match(pat: &str, path: &str) -> bool {
    let anchored = pat.ends_with('$');
    let pat = pat.trim_end_matches('$');
    let mut re = String::from("^");
    for part in pat.split('*').map(regex::escape).collect::<Vec<_>>().join(".*").chars() {
        re.push(part);
    }
    if anchored {
        re.push('$');
    }
    regex::Regex::new(&re).is_ok_and(|r| r.is_match(path))
}
