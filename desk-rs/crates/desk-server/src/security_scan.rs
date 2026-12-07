//! Проверка безопасности скиллов и MCP-серверов перед карточкой владельцу.
//!
//! По порядку: CLI [NVIDIA SkillSpector](https://github.com/NVIDIA/skillspector) (Apache-2.0; ставится у
//! владельца: `uv tool install git+https://github.com/NVIDIA/skillspector.git`), его LLM-этап — через
//! CLIProxy (`SKILLSPECTOR_PROVIDER=anthropic`, `ANTHROPIC_BASE_URL`); без ключа — только статика
//! (`--no-llm`). Нет CLI — скилл проверки из проекта (`.claude/skills/*`, в имени или описании
//! «skillspector», «security scan», «проверка скиллов»…) в короткой изолированной сессии `claude -p` только с
//! чтением файлов. Нет и его — «не проверено».
//!
//! Проверяется папка: скилл как есть; для MCP — исходники пакета (npm `npm pack`, PyPI `pip download
//! --only-binary`, Go `go mod download`; ничего не запускается) и `mcp-definition.md` с определением без
//! секретов. Отчёты — `DATA_DIR/security-scans/<проект>/`. Находки HIGH/CRITICAL (не отклонённые LLM-этапом)
//! и `DO_NOT_INSTALL` блокируют одобрение, пока владелец не укажет причину.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Версия SkillSpector, которую ставит панель (тег `v2.12.0`, Apache-2.0).
pub const SKILLSPECTOR_VERSION: &str = "2.12.0";
pub const SKILLSPECTOR_REPO: &str = "https://github.com/NVIDIA/skillspector.git";

/// `security` в конфиге: `{ "scanner": "/path/skillspector", "skill": "имя", "timeoutSecs": 600, "llmModel": "…" }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanConfig {
    pub scanner: Option<String>,
    pub skill: Option<String>,
    pub timeout: Duration,
    /// Модель LLM-этапа (`SKILLSPECTOR_MODEL`); без неё — из цепочки моделей.
    pub llm_model: Option<String>,
}

impl Default for ScanConfig {
    fn default() -> Self {
        ScanConfig { scanner: None, skill: None, timeout: Duration::from_secs(600), llm_model: None }
    }
}

impl ScanConfig {
    pub fn from_config(v: &Value) -> ScanConfig {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        ScanConfig {
            scanner: s("scanner"),
            skill: s("skill"),
            timeout: Duration::from_secs(v.get("timeoutSecs").and_then(Value::as_u64).unwrap_or(600).clamp(10, 3600)),
            llm_model: s("llmModel"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub severity: String,
    pub rule: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub line: Option<u64>,
    /// LLM-этап сканера счёл находку ложной.
    #[serde(default)]
    pub disagreed: bool,
}

/// Итог проверки. `status`: `running`, `safe`, `caution`, `high`, `unchecked`, `error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub status: String,
    #[serde(default)]
    pub recommendation: Option<String>,
    #[serde(default)]
    pub score: Option<f64>,
    /// `skillspector 2.12.0`, `скилл security-scan`, пусто — не проверено.
    #[serde(default)]
    pub scanner: Option<String>,
    #[serde(default)]
    pub llm: bool,
    #[serde(default)]
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub report: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub at: String,
}

impl Verdict {
    pub fn running() -> Verdict {
        Verdict { status: "running".into(), recommendation: None, score: None, scanner: None, llm: false, findings: vec![], report: None, note: Some("Проверка безопасности идёт…".into()), at: crate::util::iso_now() }
    }
    pub fn unchecked(note: &str) -> Verdict {
        Verdict { status: "unchecked".into(), note: Some(note.into()), ..Verdict::running() }
    }
    pub fn error(scanner: Option<String>, note: String) -> Verdict {
        Verdict { status: "error".into(), scanner, note: Some(note), ..Verdict::running() }
    }
    /// Одобрить можно только с причиной: HIGH/CRITICAL без отказа LLM-этапа, `DO_NOT_INSTALL`,
    /// а также без проверки (сканер не запустился или его нет).
    pub fn blocking(&self) -> bool {
        matches!(self.status.as_str(), "high" | "unchecked" | "error")
    }
    pub fn done(&self) -> bool {
        self.status != "running"
    }
    fn from_findings(recommendation: Option<String>, score: Option<f64>, findings: Vec<Finding>) -> String {
        let high = findings.iter().any(|f| !f.disagreed && matches!(f.severity.to_ascii_uppercase().as_str(), "HIGH" | "CRITICAL"));
        let medium = findings.iter().any(|f| !f.disagreed && f.severity.eq_ignore_ascii_case("MEDIUM"));
        let rec = recommendation.unwrap_or_default().to_ascii_uppercase();
        let _ = score;
        if high || rec == "DO_NOT_INSTALL" {
            "high".into()
        } else if medium || rec == "CAUTION" {
            "caution".into()
        } else {
            "safe".into()
        }
    }
}

fn disagreed(issue: &Value) -> bool {
    if issue.get("disagreed").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    ["llm_verdict", "llm_assessment", "llm_status", "verdict", "status", "meta_verdict", "llm_decision"].iter().any(|k| {
        issue.get(*k).map(|v| {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Object(o) => o.get("verdict").or_else(|| o.get("decision")).and_then(Value::as_str).unwrap_or("").to_string(),
                _ => String::new(),
            };
            let s = s.to_ascii_lowercase();
            s.contains("disagree") || s == "false_positive" || s == "rejected"
        }) == Some(true)
    })
}

/// JSON-отчёт SkillSpector → итог.
pub fn parse_skillspector(report: &Value) -> Verdict {
    let ra = &report["risk_assessment"];
    let recommendation = ra.get("recommendation").and_then(Value::as_str).map(String::from);
    let score = ra.get("score").and_then(Value::as_f64);
    let findings: Vec<Finding> = report
        .get("issues")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|i| Finding {
                    severity: i.get("severity").and_then(Value::as_str).unwrap_or("LOW").to_ascii_uppercase(),
                    rule: i.get("id").or_else(|| i.get("rule")).and_then(Value::as_str).unwrap_or("?").to_string(),
                    title: i.get("category").or_else(|| i.get("title")).and_then(Value::as_str).unwrap_or("").to_string(),
                    file: i["location"].get("file").and_then(Value::as_str).map(String::from),
                    line: i["location"].get("start_line").and_then(Value::as_u64),
                    disagreed: disagreed(i),
                })
                .collect()
        })
        .unwrap_or_default();
    let version = report["metadata"].get("skillspector_version").and_then(Value::as_str).unwrap_or("").to_string();
    let llm = report["metadata"].get("llm_available").and_then(Value::as_bool).unwrap_or(false) && report["metadata"].get("llm_requested").and_then(Value::as_bool).unwrap_or(false);
    Verdict {
        status: Verdict::from_findings(recommendation.clone(), score, findings.clone()),
        recommendation,
        score,
        scanner: Some(format!("skillspector {version}").trim().to_string()),
        llm,
        findings,
        report: None,
        note: if llm { None } else { Some("Только статический анализ (LLM-этап недоступен)".into()) },
        at: crate::util::iso_now(),
    }
}

/// Скилл проверки из проекта или харнеса: папка со SKILL.md, где в имени или описании — проверка безопасности.
pub fn find_scan_skill(dirs: &[PathBuf], wanted: Option<&str>) -> Option<(String, PathBuf)> {
    let keys = ["skillspector", "security scan", "security-scan", "проверка скилл", "проверки скилл", "безопасност"];
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("SKILL.md").is_file()).collect();
        entries.sort();
        for p in entries {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let head: String = std::fs::read_to_string(p.join("SKILL.md")).unwrap_or_default().chars().take(1500).collect::<String>().to_lowercase();
            let hit = match wanted {
                Some(w) => name == w,
                None => keys.iter().any(|k| name.to_lowercase().contains(k) || head.contains(k)) && (head.contains("skill") || head.contains("скилл") || head.contains("mcp")),
            };
            if hit {
                return Some((name, p));
            }
        }
    }
    None
}

/// Чем проверять (в тестах подменяется).
pub struct Scanner {
    pub config: ScanConfig,
    pub reports_dir: PathBuf,
    /// `claude.executable` из конфига.
    pub claude_exe: Option<String>,
    /// Подмена `skillspector` (тесты); иначе — `security.scanner` или PATH.
    pub scanner_override: Mutex<Option<Option<PathBuf>>>,
    /// Подмена `claude` (тесты).
    pub claude_override: Mutex<Option<Option<PathBuf>>>,
}

/// Что проверить.
pub struct Target<'a> {
    pub project: &'a str,
    /// `skill` или `mcp`.
    pub kind: &'a str,
    pub name: &'a str,
    pub dir: &'a Path,
    /// Папки, где искать скилл проверки (проект `.claude/skills`, харнес).
    pub skill_dirs: Vec<PathBuf>,
    /// Папки поиска программ.
    pub search: Vec<String>,
    /// Окружение LLM-этапа: CLIProxy (`ANTHROPIC_BASE_URL`, токен); пусто — только статика.
    pub llm_env: Vec<(String, String)>,
}

impl Scanner {
    pub fn new(config: ScanConfig, data_dir: &Path, claude_exe: Option<String>) -> Scanner {
        Scanner { config, reports_dir: data_dir.join("security-scans"), claude_exe, scanner_override: Mutex::new(None), claude_override: Mutex::new(None) }
    }

    /// Куда панель ставит SkillSpector: `DATA_DIR/tools/bin/skillspector` (uv tool в своей папке).
    pub fn tools_dir(&self) -> PathBuf {
        self.reports_dir.parent().map(|d| d.join("tools")).unwrap_or_else(|| PathBuf::from("tools"))
    }
    pub fn installed_bin(&self) -> PathBuf {
        self.tools_dir().join("bin").join("skillspector")
    }

    /// `skillspector`: подмена (тесты) → `security.scanner` → поставленный панелью → PATH.
    pub fn scanner_bin(&self, search: &[String]) -> Option<PathBuf> {
        if let Some(o) = self.scanner_override.lock().unwrap().clone() {
            return o;
        }
        if let Some(p) = &self.config.scanner {
            return desk_claude::shell_env::which_in(p, search);
        }
        let own = self.installed_bin();
        if own.is_file() {
            return Some(own);
        }
        desk_claude::shell_env::which_in("skillspector", search)
    }

    fn claude_bin(&self, search: &[String]) -> Option<PathBuf> {
        if let Some(o) = self.claude_override.lock().unwrap().clone() {
            return o;
        }
        desk_claude::shell_env::which_in(self.claude_exe.as_deref().unwrap_or("claude"), search)
    }

    fn report_path(&self, t: &Target) -> PathBuf {
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
        self.reports_dir.join(crate::project_mcp::safe(t.project)).join(format!("{}-{}-{stamp}.json", t.kind, crate::project_mcp::safe(t.name)))
    }

    /// Проверить папку. Ошибки сканера — итог `error` (одобрение без причины тогда не блокируется).
    pub async fn scan(&self, t: Target<'_>) -> Verdict {
        let report = self.report_path(&t);
        if let Some(dir) = report.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut failed: Option<Verdict> = None;
        if let Some(bin) = self.scanner_bin(&t.search) {
            let v = self.skillspector(&bin, t.dir, &report, t.llm_env.clone()).await;
            if v.status != "error" {
                return v;
            }
            failed = Some(v);
        }
        // Запасной путь — только если SkillSpector не запустился: скилл проверки владельца.
        let wanted = self.config.skill.as_deref();
        if let (Some((skill, path)), Some(claude)) = (find_scan_skill(&t.skill_dirs, wanted), self.claude_bin(&t.search)) {
            let mut v = self.with_skill(&claude, &skill, &path, t.dir, &report, t.llm_env.clone()).await;
            if let Some(f) = &failed {
                v.note = Some(format!("SkillSpector не запустился ({}) — проверено скиллом {skill}", f.note.clone().unwrap_or_default()));
            }
            return v;
        }
        if let Some(f) = failed {
            return f;
        }
        Verdict::unchecked("Не проверено: нет SkillSpector (uv tool install git+https://github.com/NVIDIA/skillspector.git) и скилла проверки в проекте")
    }

    async fn skillspector(&self, bin: &Path, dir: &Path, report: &Path, env: Vec<(String, String)>) -> Verdict {
        let llm = env.iter().any(|(k, _)| k == "ANTHROPIC_API_KEY");
        let mut cmd = desk_claude::command::tokio_command(bin);
        cmd.arg("scan").arg(dir).args(["--format", "json", "--output"]).arg(report);
        if !llm {
            cmd.arg("--no-llm");
        }
        cmd.env_clear().envs(desk_claude::shell_env::process_child_env(std::env::vars())).envs(env).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let name = Some("skillspector".to_string());
        let out = match tokio::time::timeout(self.config.timeout, cmd.output()).await {
            Err(_) => return Verdict::error(name, format!("SkillSpector не ответил за {} с", self.config.timeout.as_secs())),
            Ok(Err(e)) => return Verdict::error(name, format!("Не запустить {}: {e}", bin.display())),
            Ok(Ok(o)) => o,
        };
        // Код 1 — проверка прошла, но риск высокий; 2 — ошибка.
        let parsed = std::fs::read_to_string(report).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).or_else(|| serde_json::from_slice::<Value>(&out.stdout).ok());
        match parsed {
            Some(v) if v.get("risk_assessment").is_some() => {
                if !report.exists() {
                    let _ = std::fs::write(report, v.to_string());
                }
                let mut verdict = parse_skillspector(&v);
                verdict.report = Some(report.to_string_lossy().into_owned());
                verdict
            }
            _ => {
                let err = String::from_utf8_lossy(&out.stderr);
                let tail: String = err.lines().rev().take(5).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
                Verdict::error(name, format!("SkillSpector завершился с кодом {:?} без отчёта: {tail}", out.status.code()))
            }
        }
    }

    async fn with_skill(&self, claude: &Path, skill: &str, skill_dir: &Path, dir: &Path, report: &Path, env: Vec<(String, String)>) -> Verdict {
        let text = std::fs::read_to_string(skill_dir.join("SKILL.md")).unwrap_or_default();
        let prompt = format!(
            "Проверь безопасность скилла или MCP-сервера в текущей папке по инструкции скилла «{skill}» ниже. Только читай файлы (Read, Grep, Glob), ничего не запускай и не устанавливай, в сеть не ходи.\n\
             Последней строкой ответа дай JSON без форматирования: {{\"recommendation\":\"SAFE|CAUTION|DO_NOT_INSTALL\",\"findings\":[{{\"severity\":\"LOW|MEDIUM|HIGH|CRITICAL\",\"rule\":\"...\",\"title\":\"...\",\"file\":\"...\",\"line\":1}}]}}\n\n--- {skill}/SKILL.md ---\n{text}"
        );
        let mut cmd = desk_claude::command::tokio_command(claude);
        cmd.current_dir(dir)
            .args(["-p", &prompt, "--output-format", "text", "--allowedTools", "Read,Grep,Glob", "--disallowedTools", "Bash,Edit,Write,WebFetch,WebSearch", "--strict-mcp-config", "--mcp-config", r#"{"mcpServers":{}}"#])
            .env_clear()
            .envs(desk_claude::shell_env::process_child_env(std::env::vars()))
            .envs(env.into_iter().filter(|(k, _)| k != "ANTHROPIC_API_KEY"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let name = Some(format!("скилл {skill}"));
        let out = match tokio::time::timeout(self.config.timeout, cmd.output()).await {
            Err(_) => return Verdict::error(name, format!("Сессия проверки не ответила за {} с", self.config.timeout.as_secs())),
            Ok(Err(e)) => return Verdict::error(name, format!("Не запустить {}: {e}", claude.display())),
            Ok(Ok(o)) => o,
        };
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let json = stdout.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok().filter(|v| v.get("recommendation").is_some()));
        let Some(v) = json else {
            return Verdict::error(name, "Сессия проверки не дала итог в JSON".into());
        };
        let wrapped = serde_json::json!({
            "risk_assessment": { "recommendation": v["recommendation"] },
            "issues": v["findings"].as_array().cloned().unwrap_or_default().into_iter().map(|f| serde_json::json!({
                "id": f["rule"], "category": f["title"], "severity": f["severity"], "location": { "file": f["file"], "start_line": f["line"] }
            })).collect::<Vec<_>>(),
            "metadata": { "llm_requested": true, "llm_available": true }
        });
        let _ = std::fs::write(report, serde_json::to_string_pretty(&serde_json::json!({ "scanner": name, "result": v, "transcript_tail": stdout.chars().rev().take(4000).collect::<String>().chars().rev().collect::<String>() })).unwrap_or_default());
        let mut verdict = parse_skillspector(&wrapped);
        verdict.scanner = name;
        verdict.note = None;
        verdict.report = Some(report.to_string_lossy().into_owned());
        verdict
    }
}

/// Исходники MCP-пакета для проверки (ничего не запускается): `npx`/`bunx` — npm, `uvx`/`pipx` — PyPI, `go run` — модуль.
/// Возвращает что скачано (или почему нет).
pub async fn fetch_mcp_source(def: &Value, dest: &Path, search: &[String]) -> String {
    let cmd = def.get("command").and_then(Value::as_str).unwrap_or("");
    let base = Path::new(cmd).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let args: Vec<String> = def.get("args").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
    let pkg = || args.iter().find(|a| !a.starts_with('-') && *a != "run" && *a != "x").cloned();
    let src = dest.join("source");
    let _ = std::fs::create_dir_all(&src);
    let run = |prog: &str, a: Vec<String>, cwd: PathBuf| {
        let bin = desk_claude::shell_env::which_in(prog, search);
        let prog = prog.to_string();
        async move {
            let Some(bin) = bin else { return Err(format!("нет {prog}")) };
            let mut c = desk_claude::command::tokio_command(bin);
            c.args(&a).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
            match tokio::time::timeout(Duration::from_secs(120), c.output()).await {
                Ok(Ok(o)) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
                Ok(Ok(o)) => Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("ошибка").to_string()),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("таймаут".into()),
            }
        }
    };
    match base.as_str() {
        "npx" | "bunx" | "pnpx" => {
            let Some(p) = pkg() else { return "пакет npm не указан".into() };
            // --ignore-scripts: npm pack не запускает скрипты пакета.
            match run("npm", vec!["pack".into(), p.clone(), "--ignore-scripts".into(), "--pack-destination".into(), src.to_string_lossy().into_owned()], src.clone()).await {
                Ok(_) => {
                    for f in std::fs::read_dir(&src).into_iter().flatten().flatten() {
                        if f.path().extension().is_some_and(|e| e == "tgz") {
                            let _ = run("tar", vec!["-xzf".into(), f.path().to_string_lossy().into_owned(), "-C".into(), src.to_string_lossy().into_owned()], src.clone()).await;
                        }
                    }
                    format!("npm {p}")
                }
                Err(e) => format!("npm {p} не скачан: {e}"),
            }
        }
        "uvx" | "pipx" => {
            let Some(p) = pkg() else { return "пакет PyPI не указан".into() };
            // Только колёса: сборка sdist запустила бы чужой setup.py.
            match run("pip", vec!["download".into(), "--no-deps".into(), "--only-binary=:all:".into(), "-d".into(), src.to_string_lossy().into_owned(), p.clone()], src.clone()).await {
                Ok(_) => {
                    for f in std::fs::read_dir(&src).into_iter().flatten().flatten() {
                        if f.path().extension().is_some_and(|e| e == "whl") {
                            let _ = run("python3", vec!["-I".into(), "-m".into(), "zipfile".into(), "-e".into(), f.path().to_string_lossy().into_owned(), src.to_string_lossy().into_owned()], src.clone()).await;
                        }
                    }
                    format!("PyPI {p}")
                }
                Err(e) => format!("PyPI {p} не скачан: {e}"),
            }
        }
        "go" if args.first().map(String::as_str) == Some("run") => {
            let Some(m) = args.get(1).cloned() else { return "модуль Go не указан".into() };
            let module = if m.contains('@') { m.clone() } else { format!("{m}@latest") };
            match run("go", vec!["mod".into(), "download".into(), "-json".into(), module.clone()], src.clone()).await {
                Ok(out) => {
                    if let Some(d) = serde_json::from_str::<Value>(&out).ok().and_then(|v| v.get("Dir").and_then(Value::as_str).map(String::from)) {
                        let _ = std::fs::write(src.join("GO_MODULE_DIR.txt"), &d);
                        let _ = copy_tree(Path::new(&d), &src.join("module"));
                    }
                    format!("Go {module}")
                }
                Err(e) => format!("Go {module} не скачан: {e}"),
            }
        }
        _ => "исходников нет (готовая программа или HTTP-сервер) — проверено только определение".into(),
    }
}

/// Копия папки (без `.git` и ссылок).
pub fn copy_tree(from: &Path, to: &Path) -> std::io::Result<u64> {
    let mut n = 0;
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let name = e.file_name();
        if name == ".git" {
            continue;
        }
        let ft = e.file_type()?;
        let dst = to.join(&name);
        if ft.is_dir() {
            n += copy_tree(&e.path(), &dst)?;
        } else if ft.is_file() {
            std::fs::copy(e.path(), &dst)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Состояние сканера для окна «MCP»: установлен ли, где, версия, команда установки.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannerStatus {
    pub installed: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub pinned: String,
    /// Модель LLM-этапа (через CLIProxy); `None` — только статика.
    pub llm_model: Option<String>,
    pub install: String,
    pub uv: bool,
}

/// Версия: `skillspector --version` (первое «число.число.число» в выводе).
pub async fn version_of(bin: &Path) -> Option<String> {
    let mut cmd = child_command(bin, std::env::vars());
    cmd.arg("--version").stdin(Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(20), cmd.output()).await.ok()?.ok()?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let re = regex::Regex::new(r"\d+\.\d+\.\d+").ok()?;
    re.find(&text).map(|m| m.as_str().to_string())
}

/// Дочерний процесс с окружением без следов AppImage. Панель из AppImage выставляет
/// `PYTHONHOME=/tmp/.mount_…/usr/`, и любой внешний Python (venv `uv`, SkillSpector, MCP-серверы)
/// падает на «Python path configuration», а `uv tool install` — на пустом `encodings`.
pub(crate) fn child_command(prog: impl AsRef<std::ffi::OsStr>, vars: impl IntoIterator<Item = (String, String)>) -> tokio::process::Command {
    let mut cmd = desk_claude::command::tokio_command(prog);
    cmd.env_clear().envs(desk_claude::shell_env::process_child_env(vars));
    cmd.env_remove("PYTHONHOME");
    cmd
}

impl Scanner {
    pub fn install_command(&self) -> String {
        let t = self.tools_dir();
        format!(
            "UV_TOOL_DIR={} UV_TOOL_BIN_DIR={} uv tool install --python 3.12 'skillspector @ git+{SKILLSPECTOR_REPO}@v{SKILLSPECTOR_VERSION}'",
            t.join("uv").display(),
            t.join("bin").display()
        )
    }

    pub async fn status(&self, search: &[String], llm_model: Option<String>) -> ScannerStatus {
        let bin = self.scanner_bin(search);
        let version = match &bin {
            Some(b) => version_of(b).await,
            None => None,
        };
        ScannerStatus {
            installed: bin.is_some(),
            path: bin.map(|b| b.to_string_lossy().into_owned()),
            version,
            pinned: SKILLSPECTOR_VERSION.into(),
            llm_model,
            install: self.install_command(),
            uv: desk_claude::shell_env::which_in("uv", search).is_some(),
        }
    }

    /// Поставить SkillSpector в `DATA_DIR/tools` (uv tool, закреплённая версия) и проверить лицензию пакета.
    pub async fn install(&self, search: &[String]) -> anyhow::Result<ScannerStatus> {
        let uv = desk_claude::shell_env::which_in("uv", search).ok_or_else(|| anyhow::anyhow!("Нет uv: поставьте его (curl -LsSf https://astral.sh/uv/install.sh | sh или pacman -S uv) и повторите"))?;
        let t = self.tools_dir();
        std::fs::create_dir_all(t.join("bin"))?;
        let spec = format!("skillspector @ git+{SKILLSPECTOR_REPO}@v{SKILLSPECTOR_VERSION}");
        let mut cmd = child_command(uv, std::env::vars());
        cmd.args(["tool", "install", "--force", "--python", "3.12", &spec])
            .env("UV_TOOL_DIR", t.join("uv"))
            .env("UV_TOOL_BIN_DIR", t.join("bin"))
            .env("PATH", search.join(&desk_claude::command::PATH_SEP.to_string()))
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(900), cmd.output()).await.map_err(|_| anyhow::anyhow!("Установка не закончилась за 15 минут"))??;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            anyhow::bail!("uv tool install: {}", err.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
        }
        // Лицензия из метаданных пакета: только разрешительная.
        let license = find_metadata_license(&t.join("uv"));
        match license.as_deref() {
            Some(l) if l.contains("Apache") || l.contains("MIT") || l.contains("BSD") => {}
            Some(l) => {
                let _ = std::fs::remove_file(self.installed_bin());
                anyhow::bail!("Лицензия SkillSpector «{l}» не разрешительная — установка отменена");
            }
            None => tracing::warn!("SkillSpector: лицензия в метаданных не найдена"),
        }
        tracing::info!("SkillSpector {SKILLSPECTOR_VERSION} поставлен в {} (лицензия {:?})", t.display(), license);
        Ok(self.status(search, None).await)
    }
}

/// `License-Expression`/`License` из `skillspector-*.dist-info/METADATA` в папке uv tool.
fn find_metadata_license(dir: &Path) -> Option<String> {
    fn walk(d: &Path, depth: usize) -> Option<PathBuf> {
        if depth > 7 {
            return None;
        }
        for e in std::fs::read_dir(d).ok()?.flatten() {
            let p = e.path();
            let n = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() {
                if n.starts_with("skillspector-") && n.ends_with(".dist-info") && p.join("METADATA").is_file() {
                    return Some(p.join("METADATA"));
                }
                if let Some(f) = walk(&p, depth + 1) {
                    return Some(f);
                }
            }
        }
        None
    }
    let text = std::fs::read_to_string(walk(dir, 0)?).ok()?;
    text.lines().find_map(|l| l.strip_prefix("License-Expression:").or_else(|| l.strip_prefix("License:")).map(|v| v.trim().to_string())).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn children_get_no_appimage_pythonhome() {
        // Панель из AppImage: PYTHONHOME на точку монтирования ломает внешний Python (SkillSpector, uv).
        let vars = vec![("PYTHONHOME".to_string(), "/tmp/.mount_SLVS_TEST/usr/".to_string()), ("HOME".to_string(), "/home/u".to_string())];
        let out = child_command("env", vars).output().await.unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(!text.contains("PYTHONHOME"), "Python-окружение AppImage дочерним процессам не передаётся: {text}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn version_is_parsed_from_scanner_output() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("skillspector");
        std::fs::write(&bin, "#!/bin/sh\necho 'SkillSpector v2.12.0'\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(version_of(&bin).await.as_deref(), Some("2.12.0"));
    }
}
