use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::SystemTime;

use serde_json::Value;

use super::transcript::{active_text, json_u64, norm_status, TranscriptState};
use super::ProgressItem;

// ---------- инкрементальное чтение ----------

#[derive(Debug, Default)]
pub(super) struct CachedTranscript {
    len: u64,
    mtime: Option<SystemTime>,
    /// До какого байта прочитано (начало недописанной строки).
    pub(super) offset: u64,
    pub(super) state: TranscriptState,
}

impl CachedTranscript {
    /// Дочитывает файл: при первом чтении — только хвост `tail` байт, дальше — дописанное.
    pub(super) fn refresh(&mut self, path: &Path, tail: u64) -> std::io::Result<()> {
        let meta = std::fs::metadata(path)?;
        let len = meta.len();
        let mtime = meta.modified().ok();
        if len == self.len && mtime == self.mtime {
            return Ok(());
        }
        if len < self.offset {
            // Файл переписан — начинаем заново.
            *self = CachedTranscript::default();
        }
        let mut f = std::fs::File::open(path)?;
        let mut start = self.offset;
        // Первое чтение большого файла: только хвост, а начало первой (обрезанной) строки — мимо.
        let skip_partial = self.len == 0 && self.offset == 0 && len > tail;
        if skip_partial {
            start = len - tail;
        }
        f.seek(SeekFrom::Start(start))?;
        let mut buf = Vec::with_capacity((len - start) as usize);
        f.take(len - start).read_to_end(&mut buf)?;
        let from = if skip_partial { buf.iter().position(|&b| b == b'\n').map_or(buf.len(), |p| p + 1) } else { 0 };
        let end = buf.iter().rposition(|&b| b == b'\n').map(|p| p + 1).unwrap_or(from).max(from);
        self.state.feed(&String::from_utf8_lossy(&buf[from..end]));
        self.offset = start + end as u64;
        self.len = len;
        self.mtime = mtime;
        Ok(())
    }
}

/// Задачи Claude Code 2.1 на диске: `~/.claude/tasks/<сессия>/<id>.json` — текущее состояние без
/// удалённых, не зависит от того, сколько транскрипта прочитано.
pub fn read_task_dir(dir: &Path) -> Option<Vec<ProgressItem>> {
    let mut items: Vec<(u64, ProgressItem)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| {
            let v: Value = serde_json::from_slice(&std::fs::read(p).ok()?).ok()?;
            let id = v.get("id").and_then(json_u64)?;
            let status = norm_status(v.get("status").and_then(Value::as_str));
            let text = active_text(&v, &status, "subject");
            Some((id, ProgressItem { text: text.unwrap_or_else(|| format!("#{id}")), status }))
        })
        .collect();
    if items.is_empty() {
        return None;
    }
    items.sort_by_key(|(id, _)| *id);
    Some(items.into_iter().map(|(_, i)| i).collect())
}
