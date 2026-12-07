use super::*;

// ---------- хранилище ----------

/// Запись с меткой времени (ISO 8601).
pub trait Stamped: Clone + PartialEq + Serialize + serde::de::DeserializeOwned {
    fn ts(&self) -> &str;
}

impl Stamped for UsageRecord {
    fn ts(&self) -> &str {
        &self.ts
    }
}

/// Записи `DATA_DIR/usage/<prefix>-YYYY-MM.jsonl` и их копия в памяти за последний месяц.
pub struct UsageStore<T: Stamped = UsageRecord> {
    dir: PathBuf,
    prefix: &'static str,
    records: Mutex<Option<Vec<T>>>,
}

fn month_file(dir: &FsPath, prefix: &str, t: DateTime<Utc>) -> PathBuf {
    dir.join(format!("{prefix}-{}.jsonl", t.format("%Y-%m")))
}

pub fn parse_ts(ts: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(ts).ok().map(|t| t.with_timezone(&Utc))
}

impl<T: Stamped> UsageStore<T> {
    pub fn new(dir: PathBuf, prefix: &'static str) -> UsageStore<T> {
        UsageStore { dir, prefix, records: Mutex::new(None) }
    }

    pub fn dir(&self) -> &FsPath {
        &self.dir
    }

    fn load(&self) -> Vec<T> {
        let now = Utc::now();
        let since = now - chrono::Duration::days(KEEP_DAYS);
        let mut files = vec![month_file(&self.dir, self.prefix, since), month_file(&self.dir, self.prefix, now)];
        files.dedup();
        let mut out = Vec::new();
        for f in files {
            let Ok(text) = std::fs::read_to_string(&f) else { continue };
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                match serde_json::from_str::<T>(line) {
                    Ok(r) if parse_ts(r.ts()).is_some_and(|t| t >= since) => out.push(r),
                    Ok(_) => {}
                    Err(e) => tracing::warn!("{}: битая строка: {e}", f.display()),
                }
            }
        }
        out.sort_by(|a, b| a.ts().cmp(b.ts()));
        out
    }

    /// Дописать запись в файл месяца и в память.
    pub fn append(&self, r: T) -> std::io::Result<()> {
        let t = parse_ts(r.ts()).unwrap_or_else(Utc::now);
        std::fs::create_dir_all(&self.dir)?;
        let mut line = serde_json::to_string(&r).map_err(std::io::Error::other)?;
        line.push('\n');
        OpenOptions::new().create(true).append(true).open(month_file(&self.dir, self.prefix, t))?.write_all(line.as_bytes())?;
        let mut guard = self.records.lock().unwrap();
        let records = guard.get_or_insert_with(|| self.load_without(&r));
        records.push(r);
        let since = Utc::now() - chrono::Duration::days(KEEP_DAYS);
        if records.first().and_then(|x| parse_ts(x.ts())).is_some_and(|t| t < since) {
            records.retain(|x| parse_ts(x.ts()).is_some_and(|t| t >= since));
        }
        Ok(())
    }

    /// Загрузка до первой записи: только что дописанная строка уже в файле.
    fn load_without(&self, r: &T) -> Vec<T> {
        let mut all = self.load();
        if let Some(i) = all.iter().rposition(|x| x == r) {
            all.remove(i);
        }
        all
    }

    /// Записи за последний месяц, старые первыми.
    pub fn records(&self) -> Vec<T> {
        let mut guard = self.records.lock().unwrap();
        guard.get_or_insert_with(|| self.load()).clone()
    }
}
