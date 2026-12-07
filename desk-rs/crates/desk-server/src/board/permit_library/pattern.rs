//! Шаблоны разрешений: разбор и приведение к одному виду.

// ---------- шаблоны ----------

/// Разобранный шаблон (синтаксис правил Claude Code).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pat {
    /// `Bash(cargo test:*)`, `Bash(cargo test *)`.
    BashPrefix(String),
    /// `Bash(make)`.
    BashExact(String),
    /// `Edit(<worktree>/**)`, `Read(<project>/**)`, `Edit(~/.bashrc)`.
    Path { tool: String, glob: String },
    /// `WebFetch(domain:docs.rs)`.
    Domain(String),
    /// `WebSearch`, `mcp__srv`, `mcp__srv__tool`.
    Tool(String),
}

const PATH_TOOLS: [&str; 7] = ["Read", "Edit", "Write", "MultiEdit", "NotebookEdit", "Grep", "Glob"];
/// Одно слово этих команд — «что угодно»: такой шаблон шире любого свидетельства.
const BROAD: [&str; 22] = [
    "sh", "bash", "zsh", "dash", "fish", "eval", "exec", "env", "xargs", "python", "python3", "node", "perl", "ruby", "npx", "bunx", "deno", "source",
    ".", "command", "nohup", "timeout",
];

/// У этих команд всё решает подкоманда: `git status` и `git push` — разные вещи.
const SUBCOMMANDS: [&str; 10] = ["git", "gh", "glab", "cargo", "npm", "yarn", "pnpm", "docker", "kubectl", "bun"];

/// Разобрать и проверить шаблон; ошибка — по-русски, для страницы настроек.
pub fn parse(pattern: &str) -> Result<Pat, String> {
    let p = pattern.trim();
    if p.is_empty() {
        return Err("Пустой шаблон".into());
    }
    let (tool, inner) = match p.find('(') {
        Some(i) if p.ends_with(')') => (&p[..i], Some(p[i + 1..p.len() - 1].trim())),
        Some(_) => return Err("Скобки шаблона не закрыты".into()),
        None => (p, None),
    };
    if !tool.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') || tool.is_empty() {
        return Err(format!("Непонятный инструмент «{tool}»"));
    }
    match (tool, inner) {
        ("Bash", None) | ("Bash", Some("*" | "" | ":*")) => Err("Слишком широко: любая команда Bash. Укажите команду, например Bash(cargo test:*)".into()),
        ("Bash", Some(c)) => {
            let (cmd, prefix) = match c.strip_suffix(":*").or_else(|| c.strip_suffix(" *")).or_else(|| c.strip_suffix('*')) {
                Some(x) => (x.trim(), true),
                None => (c, false),
            };
            if cmd.is_empty() || cmd.starts_with('-') || cmd.starts_with('*') {
                return Err("Нужна команда в начале шаблона".into());
            }
            if cmd.chars().any(|ch| matches!(ch, ';' | '&' | '|' | '$' | '`' | '>' | '<' | '\n' | '*')) {
                return Err("В шаблоне Bash не бывает ; & | $ ` > < и * в середине".into());
            }
            let words: Vec<&str> = cmd.split_whitespace().collect();
            if prefix && words.len() == 1 && BROAD.contains(&words[0]) {
                return Err(format!("Слишком широко: «{}» запускает что угодно", words[0]));
            }
            if prefix && words.len() == 1 && SUBCOMMANDS.contains(&words[0]) {
                return Err(format!("Слишком широко: укажите подкоманду, например Bash({} status:*)", words[0]));
            }
            let norm = words.join(" ");
            Ok(if prefix { Pat::BashPrefix(norm) } else { Pat::BashExact(norm) })
        }
        (t, None) if PATH_TOOLS.contains(&t) => Err(format!("Слишком широко: {t} по всему диску. Укажите путь, например {t}(<worktree>/**)")),
        (t, Some(g)) if PATH_TOOLS.contains(&t) => {
            let g = g.trim_start_matches("//").to_string();
            let g = if g.starts_with("<worktree>") || g.starts_with("<project>") || g.starts_with('~') || g.starts_with('/') { g } else { format!("/{g}") };
            let root = g.trim_end_matches("/**").trim_end_matches("/*").trim_end_matches('*');
            if matches!(root, "" | "/" | "~" | "~/") || g == "**" {
                return Err("Слишком широко: весь диск или весь домашний каталог".into());
            }
            Ok(Pat::Path { tool: t.to_string(), glob: g })
        }
        ("WebFetch", Some(d)) => match d.strip_prefix("domain:").map(str::trim) {
            Some(d) if !d.is_empty() && !d.contains('*') && !d.contains('/') => Ok(Pat::Domain(d.to_lowercase())),
            _ => Err("WebFetch: только domain:<хост>".into()),
        },
        (t, None) => Ok(Pat::Tool(t.to_string())),
        (t, Some(_)) => Err(format!("{t}: у этого инструмента шаблон без скобок")),
    }
}

/// Один вид записи шаблона: `Bash(x *)`, `Bash(x*)` и `Bash(x:*)` — одно и то же.
pub fn canonical(pattern: &str) -> String {
    match parse(pattern) {
        Ok(Pat::BashPrefix(c)) => format!("Bash({c}:*)"),
        Ok(Pat::BashExact(c)) => format!("Bash({c})"),
        Ok(Pat::Path { tool, glob }) => format!("{tool}({glob})"),
        Ok(Pat::Domain(d)) => format!("WebFetch(domain:{d})"),
        Ok(Pat::Tool(t)) => t,
        Err(_) => pattern.trim().to_string(),
    }
}
