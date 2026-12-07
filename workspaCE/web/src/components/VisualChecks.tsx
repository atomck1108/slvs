import { useMemo, useState } from 'react';
import type { ProjectSettings, QualitySettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { relativeTime } from '../format.ts';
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
        const t = Number.parseFloat(r.threshold.replace(',', '.'));
        if (Number.isFinite(t) && t >= 0) o.threshold = t;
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
      <h3 className="quality-sub">Снимки интерфейса</h3>
      <p className="small muted">
        Команда кладёт PNG в папку <code>$VISUAL_OUT</code>. Если в ветке задачи поменялись файлы под шаблоном, панель снимает базовую ветку («до», кэш по
        коммиту) и ветку задачи («после») и сравнивает по пикселям. Разница сверх порога уходит ревьюеру, а если ревью выключено — куратору; на
        странице задачи видны «до», «после» и карта разницы. Не получился снимок «после» — возврат, как при упавшей проверке.
        {rows.length === 0 && ' Не подключено.'}
      </p>
      <div className="vis-rows">
        {rows.map((r, i) => (
          <div
            className="vis-row"
            key={i}
          >
            <input
              aria-label="Название"
              placeholder="название"
              value={r.name}
              onChange={(e) => setRow(i, { name: e.target.value })}
            />
            <input
              className="vis-cmd"
              aria-label="Команда снимков"
              placeholder='команда: … "$VISUAL_OUT/menu.png"'
              value={r.command}
              onChange={(e) => setRow(i, { command: e.target.value })}
            />
            <input
              aria-label="Только если поменялись"
              placeholder="только если: *.tsx, *.css"
              value={r.onlyIf}
              onChange={(e) => setRow(i, { onlyIf: e.target.value })}
            />
            <input
              aria-label="Папка снимков в дереве"
              placeholder="папка (или $VISUAL_OUT)"
              value={r.dir}
              onChange={(e) => setRow(i, { dir: e.target.value })}
            />
            <input
              aria-label="Порог, % пикселей"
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
              Убрать
            </button>
          </div>
        ))}
      </div>
      <button
        type="button"
        className="btn small"
        onClick={() => setRows((x) => [...x, { name: '', command: '', onlyIf: '', dir: '', threshold: '' }])}
      >
        + Проверка снимков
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
                Добавить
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
        label="Разница сверх порога — возврат задачи"
        hint="по умолчанию нет: разница идёт ревьюеру или куратору"
      />
      <div className="settings-save">
        {state.error && <span className="small error-text">{state.error}</span>}
        {state.saved && !dirty && <span className="small muted">Сохранено · действует сразу</span>}
        <button
          type="button"
          className="btn"
          disabled={state.busy || !dirty}
          onClick={() => void save()}
        >
          {state.busy ? 'Сохраняю…' : 'Сохранить снимки'}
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

const STATUS: Record<string, string> = { ok: 'без заметной разницы', diff: 'есть разница', fail: 'снимки не получились', skipped: 'не понадобились' };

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
        <div className="vis-empty small muted">нет</div>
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
      <h2 className="card-title">Снимки интерфейса</h2>
      <p className="small muted">
        Прогон {relativeTime(run.at)} · {STATUS[run.status] ?? run.status}
        {run.base ? ` · база ${run.base.slice(0, 10)}` : ''}
      </p>
      {run.checks.map((c, i) => (
        <div
          className="vis-check"
          key={i}
        >
          <p className="small">
            <strong>{c.name}</strong> <code className="small">{c.command}</code>
            {c.skipped ? <span className="muted"> · пропущена (нет изменений под шаблоном)</span> : <span className="muted"> · {c.secs} с</span>}
          </p>
          {c.error && <div className="banner error small">{c.error}</div>}
          {c.baseNote && <p className="small muted">{c.baseNote}</p>}
          {c.images.map((im) => (
            <div
              className="vis-pair"
              key={im.name}
            >
              <p className="small">
                <span className={`chip tiny ${im.over ? 'warn' : 'ok'}`}>{im.before ? `${im.changedPct}%` : 'новый'}</span> {im.name}
                <span className="muted">
                  {' '}
                  · {im.width}×{im.height}
                  {im.before ? ` · средняя разница ${im.meanDelta}` : ''}
                  {im.sizeChanged ? ' · размер другой' : ''} · порог {c.threshold}%
                </span>
              </p>
              <div className="vis-grid">
                <Shot
                  src={url(im.before)}
                  label="до"
                  alt={`${im.name} до`}
                />
                <Shot
                  src={url(im.after)}
                  label="после"
                  alt={`${im.name} после`}
                />
                <Shot
                  src={url(im.heat)}
                  label="разница"
                  alt={`${im.name} карта разницы`}
                />
              </div>
            </div>
          ))}
          {c.tail && (c.error || c.baseNote) && (
            <details>
              <summary className="small muted">вывод</summary>
              <pre className="quality-tail">{c.tail}</pre>
            </details>
          )}
        </div>
      ))}
    </section>
  );
}
