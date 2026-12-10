import { useMemo, useState } from 'react';
import type { ProjectSettings, QualitySettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { relativeTime } from '../format.ts';
import { t, tMap } from '../i18n/index.ts';
import { Toggle } from './SettingsView.tsx';
import './VisualChecks.css';

/**
 * Визуальные проверки (`board/visual.rs`): команда кладёт PNG в `$VISUAL_OUT`, панель снимает базу («до»,
 * кэш по коммиту) и ветку задачи («после»), сравнивает по пикселям. Настройки — `quality.visual` проекта,
 * снимки — на странице задачи.
 */

interface ShotSetting {
  name?: string;
  command?: string;
  onlyIf?: string;
  dir?: string;
  threshold?: number;
  timeout?: number;
}

interface VisualSetting {
  checks?: ShotSetting[];
  failOnDiff?: boolean;
}

interface Row {
  name: string;
  command: string;
  onlyIf: string;
  dir: string;
  threshold: string;
}

interface VisualSuggestion {
  name: string;
  command: string;
  onlyIf: string;
  why: string;
}

const toRows = (v: VisualSetting): Row[] =>
  (v.checks ?? []).map((c) => ({ name: c.name ?? '', command: c.command ?? '', onlyIf: c.onlyIf ?? '', dir: c.dir ?? '', threshold: typeof c.threshold === 'number' ? String(c.threshold) : '' }));

/** Подраздел «Проверка перед слиянием»: проверки снимков, порог, «разница — возврат». */
export function VisualChecksSettings({ project, onSaved }: { project: ProjectSettings; onSaved: (i: SettingsInfo) => void }) {
  const quality = useMemo(() => (project.quality && typeof project.quality === 'object' ? (project.quality as QualitySettings & { visual?: VisualSetting }) : {}), [project.quality]);
  const orig = quality.visual ?? {};
  const [rows, setRows] = useState<Row[]>(() => toRows(orig));
  const [failOnDiff, setFailOnDiff] = useState(orig.failOnDiff === true);
  const [state, setState] = useState<{ busy?: boolean; error?: string; saved?: boolean }>({});
  const sugg = useApi<{ suggestions: VisualSuggestion[]; connected: boolean }>(`/api/p/${encodeURIComponent(project.id)}/board/visual/suggest`);
  const dirty = JSON.stringify({ rows, failOnDiff }) !== JSON.stringify({ rows: toRows(orig), failOnDiff: orig.failOnDiff === true });
  const setRow = (i: number, patch: Partial<Row>) => {
    setState({});
    setRows((r) => r.map((x, j) => (j === i ? { ...x, ...patch } : x)));
  };
  const added = new Set(rows.map((r) => r.command.trim()));
  const suggestions = (sugg.data?.suggestions ?? []).filter((s) => !added.has(s.command));

  const save = async () => {
    setState({ busy: true });
    const checks: ShotSetting[] = rows
      .filter((r) => r.command.trim())
      .map((r) => {
        const o: ShotSetting = { name: r.name.trim() || r.command.trim().slice(0, 40), command: r.command.trim() };
        if (r.onlyIf.trim()) o.onlyIf = r.onlyIf.trim();
        if (r.dir.trim()) o.dir = r.dir.trim();
        const th = Number.parseFloat(r.threshold.replace(',', '.'));
        if (Number.isFinite(th) && th >= 0) o.threshold = th;
        return o;
      });
    try {
      onSaved(await api<SettingsInfo>(`/api/settings/projects/${project.id}`, { method: 'PUT', json: { quality: { ...quality, visual: { ...orig, checks, failOnDiff } } } }));
      setState({ saved: true });
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };

  return (
    <div className="vis-settings">
      <h3 className="quality-sub">{t('stats.visual.title')}</h3>
      <p className="small muted">
        {t('stats.visual.intro1')} <code>$VISUAL_OUT</code>. {t('stats.visual.intro2')}
        {rows.length === 0 && ` ${t('stats.visual.notConnected')}`}
      </p>
      <div className="vis-rows">
        {rows.map((r, i) => (
          <div
            className="vis-row"
            key={i}
          >
            <input
              aria-label={t('stats.visual.name')}
              placeholder={t('stats.visual.namePlaceholder')}
              value={r.name}
              onChange={(e) => setRow(i, { name: e.target.value })}
            />
            <input
              className="vis-cmd"
              aria-label={t('stats.visual.command')}
              placeholder={t('stats.visual.commandPlaceholder')}
              value={r.command}
              onChange={(e) => setRow(i, { command: e.target.value })}
            />
            <input
              aria-label={t('stats.visual.onlyIf')}
              placeholder={t('stats.visual.onlyIfPlaceholder')}
              value={r.onlyIf}
              onChange={(e) => setRow(i, { onlyIf: e.target.value })}
            />
            <input
              aria-label={t('stats.visual.dir')}
              placeholder={t('stats.visual.dirPlaceholder')}
              value={r.dir}
              onChange={(e) => setRow(i, { dir: e.target.value })}
            />
            <input
              aria-label={t('stats.visual.threshold')}
              placeholder="0.5 %"
              inputMode="decimal"
              value={r.threshold}
              onChange={(e) => setRow(i, { threshold: e.target.value })}
            />
            <button
              type="button"
              className="btn small ghost"
              onClick={() => {
                setState({});
                setRows((x) => x.filter((_, j) => j !== i));
              }}
            >
              {t('stats.visual.remove')}
            </button>
          </div>
        ))}
      </div>
      <button
        type="button"
        className="btn small"
        onClick={() => setRows((x) => [...x, { name: '', command: '', onlyIf: '', dir: '', threshold: '' }])}
      >
        {t('stats.visual.add')}
      </button>
      {suggestions.length > 0 && (
        <ul className="quality-suggest">
          {suggestions.map((s) => (
            <li key={s.command}>
              <button
                type="button"
                className="btn small"
                onClick={() => setRows((x) => [...x, { name: s.name, command: s.command, onlyIf: s.onlyIf, dir: '', threshold: '' }])}
              >
                {t('common.add')}
              </button>
              <code>{s.command}</code>
              <span className="small muted">{s.why}</span>
            </li>
          ))}
        </ul>
      )}
      <Toggle
        checked={failOnDiff}
        onChange={(v) => {
          setState({});
          setFailOnDiff(v);
        }}
        label={t('stats.visual.failOnDiff')}
        hint={t('stats.visual.failOnDiffHint')}
      />
      <div className="settings-save">
        {state.error && <span className="small error-text">{state.error}</span>}
        {state.saved && !dirty && <span className="small muted">{t('stats.visual.savedNow')}</span>}
        <button
          type="button"
          className="btn"
          disabled={state.busy || !dirty}
          onClick={() => void save()}
        >
          {state.busy ? t('common.saving') : t('stats.visual.save')}
        </button>
      </div>
    </div>
  );
}

interface ImageDiff {
  name: string;
  before: string | null;
  after: string;
  heat: string | null;
  changedPct: number;
  meanDelta: number;
  sizeChanged: boolean;
  width: number;
  height: number;
  over: boolean;
}

interface ShotRun {
  name: string;
  command: string;
  ok: boolean;
  skipped: boolean;
  threshold: number;
  secs: number;
  error: string | null;
  tail: string;
  baseNote: string | null;
  images: ImageDiff[];
}

interface VisualRun {
  at: string;
  base: string;
  status: string;
  checks: ShotRun[];
}

const STATUS: Record<string, string> = tMap({ ok: 'stats.visual.status.ok', diff: 'stats.visual.status.diff', fail: 'stats.visual.status.fail', skipped: 'stats.visual.status.skipped' });

function Shot({ src, label, alt }: { src: string | null; label: string; alt: string }) {
  return (
    <figure className="vis-shot">
      {src ? (
        <a
          href={src}
          target="_blank"
          rel="noreferrer"
        >
          <img
            src={src}
            alt={alt}
            loading="lazy"
          />
        </a>
      ) : (
        <div className="vis-empty small muted">{t('stats.visual.none')}</div>
      )}
      <figcaption className="small muted">{label}</figcaption>
    </figure>
  );
}

/** Карточка страницы задачи: «до», «после» и карта разницы последнего прогона. */
export function TaskVisualCard({ projectId, taskId, tick }: { projectId: string; taskId: string; tick: number }) {
  const { data } = useApi<{ configured: boolean; run: VisualRun | null }>(`/api/p/${encodeURIComponent(projectId)}/board/tasks/${encodeURIComponent(taskId)}/visual`, tick);
  if (!data?.run) return null;
  const run = data.run;
  const url = (p: string | null) => (p ? `/api/p/${encodeURIComponent(projectId)}/board/visual/file?path=${encodeURIComponent(p)}&v=${encodeURIComponent(run.at)}` : null);
  return (
    <section className="card">
      <h2 className="card-title">{t('stats.visual.title')}</h2>
      <p className="small muted">
        {t('stats.visual.run', { when: relativeTime(run.at) })} · {STATUS[run.status] ?? run.status}
        {run.base ? t('stats.visual.base', { base: run.base.slice(0, 10) }) : ''}
      </p>
      {run.checks.map((c, i) => (
        <div
          className="vis-check"
          key={i}
        >
          <p className="small">
            <strong>{c.name}</strong> <code className="small">{c.command}</code>
            {c.skipped ? <span className="muted"> · {t('stats.visual.skipped')}</span> : <span className="muted"> · {t('common.dur.s', { s: c.secs })}</span>}
          </p>
          {c.error && <div className="banner error small">{c.error}</div>}
          {c.baseNote && <p className="small muted">{c.baseNote}</p>}
          {c.images.map((im) => (
            <div
              className="vis-pair"
              key={im.name}
            >
              <p className="small">
                <span className={`chip tiny ${im.over ? 'warn' : 'ok'}`}>{im.before ? `${im.changedPct}%` : t('stats.visual.new')}</span> {im.name}
                <span className="muted">
                  {' '}
                  · {im.width}×{im.height}
                  {im.before ? t('stats.visual.meanDelta', { n: im.meanDelta }) : ''}
                  {im.sizeChanged ? t('stats.visual.sizeChanged') : ''} · {t('stats.visual.thresholdN', { n: c.threshold })}
                </span>
              </p>
              <div className="vis-grid">
                <Shot
                  src={url(im.before)}
                  label={t('stats.visual.before')}
                  alt={t('stats.visual.altBefore', { name: im.name })}
                />
                <Shot
                  src={url(im.after)}
                  label={t('stats.visual.after')}
                  alt={t('stats.visual.altAfter', { name: im.name })}
                />
                <Shot
                  src={url(im.heat)}
                  label={t('stats.visual.diff')}
                  alt={t('stats.visual.altDiff', { name: im.name })}
                />
              </div>
            </div>
          ))}
          {c.tail && (c.error || c.baseNote) && (
            <details>
              <summary className="small muted">{t('stats.visual.output')}</summary>
              <pre className="quality-tail">{c.tail}</pre>
            </details>
          )}
        </div>
      ))}
    </section>
  );
}
