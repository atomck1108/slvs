import { useEffect, useState } from 'react';
import type { ModelEntry, ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { Field, Toggle } from './SettingsView.tsx';

/**
 * Разделы страницы «Настройки проекта», которые берегут токены: модель по фазам задачи, пробуждение
 * куратора по событиям доски и «Знания проекта» (справка о репозитории в промптах агентов, заметки
 * владельца, уроки). Сохраняются сразу и действуют без перезапуска (с новых сессий агентов).
 */

type Phase = 'planning' | 'running' | 'review';
const PHASES: [Phase, string, string][] = [
  ['planning', 'Planning', 'план задачи — лучше сильная модель'],
  ['running', 'Running', 'работа по плану — можно дешевле'],
  ['review', 'Review', 'самопроверка — лучше сильная модель'],
];

interface Lesson {
  at: string;
  text: string;
  task?: string;
  /** Откуда: «#12 · проверка не прошла» (возврат задачи). */
  source?: string;
  /** Сколько раз повторился (0 и 1 — один раз). */
  weight?: number;
}

interface BriefInfo {
  enabled: boolean;
  summaryEnabled: boolean;
  map: string;
  generatedAt: string | null;
  summary: string | null;
  notes: string;
  lessons: Lesson[];
  lessonsCap: number;
  chars: number;
}

const obj = (v: unknown): Record<string, unknown> => (typeof v === 'object' && v !== null ? (v as Record<string, unknown>) : {});
const num = (v: unknown, d: number) => (typeof v === 'number' && Number.isFinite(v) ? v : d);

export function ProjectTokensCards({ project, models, onSaved }: { project: ProjectSettings; models: ModelEntry[]; onSaved: (i: SettingsInfo) => void }) {
  return (
    <>
      <PhaseModelsCard
        project={project}
        models={models}
        onSaved={onSaved}
      />
      <KnowledgeCard
        project={project}
        onSaved={onSaved}
      />
    </>
  );
}

function PhaseModelsCard({ project, models, onSaved }: { project: ProjectSettings; models: ModelEntry[]; onSaved: (i: SettingsInfo) => void }) {
  const pm = obj(project.phaseModels);
  const wake = obj(project.curatorWake);
  const init = () => ({
    planning: typeof pm.planning === 'string' ? pm.planning : 'auto',
    running: typeof pm.running === 'string' ? pm.running : 'auto',
    review: typeof pm.review === 'string' ? pm.review : 'auto',
    debounce: String(num(wake.debounceSeconds, 10)),
    fallback: String(num(wake.fallbackMinutes, 10)),
  });
  const [d, setD] = useState(init);
  const [state, setState] = useState<{ busy?: boolean; error?: string; saved?: boolean }>({});
  useEffect(() => setD(init()), [project.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const dirty = JSON.stringify(d) !== JSON.stringify(init());
  const save = async () => {
    setState({ busy: true });
    try {
      const next = await api<SettingsInfo>(`/api/settings/projects/${project.id}`, {
        method: 'PUT',
        json: {
          phaseModels: { planning: d.planning || 'auto', running: d.running || 'auto', review: d.review || 'auto' },
          curatorWake: { debounceSeconds: Math.max(0, Math.round(Number(d.debounce) || 0)), fallbackMinutes: Math.max(0, Number(d.fallback) || 0) },
        },
      });
      onSaved(next);
      setState({ saved: true });
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  return (
    <section className="card">
      <div className="card-title">Модели по фазам и пробуждение куратора</div>
      <p className="muted small">
        «auto» — как раньше: модель задачи на всех фазах. «router» — маршрутизатор выбирает по фазе и итогам моделей в проекте. Своя модель задачи
        (выбор владельца) главнее.
      </p>
      <div className="settings-grid">
        {PHASES.map(([k, label, hint]) => (
          <Field
            key={k}
            label={label}
            hint={hint}
          >
            <input
              list={`phase-models-${project.id}`}
              value={d[k]}
              placeholder="auto"
              onChange={(e) => {
                setState({});
                setD((x) => ({ ...x, [k]: e.target.value.trim() }));
              }}
            />
          </Field>
        ))}
        <datalist id={`phase-models-${project.id}`}>
          <option value="auto">как раньше</option>
          <option value="router">маршрутизатор</option>
          {models.map((m) => (
            <option
              key={m.id}
              value={m.id}
            >
              {m.label}
            </option>
          ))}
        </datalist>
        <Field
          label="Сбор событий доски, с"
          hint="события за это время — куратору одним сообщением"
        >
          <input
            type="number"
            min={0}
            value={d.debounce}
            onChange={(e) => {
              setState({});
              setD((x) => ({ ...x, debounce: e.target.value }));
            }}
          />
        </Field>
        <Field
          label="Запасная проверка, мин"
          hint="тишина столько — проверить, не встал ли куратор (0 — нет)"
        >
          <input
            type="number"
            min={0}
            step={1}
            value={d.fallback}
            onChange={(e) => {
              setState({});
              setD((x) => ({ ...x, fallback: e.target.value }));
            }}
          />
        </Field>
      </div>
      <div className="settings-inline">
        <button
          type="button"
          className="btn small"
          disabled={state.busy || !dirty}
          onClick={() => void save()}
        >
          {state.busy ? 'Сохраняю…' : 'Сохранить'}
        </button>
        {state.saved && !dirty && <span className="small muted">Сохранено · действует сразу</span>}
        {state.error && <span className="small error-text">{state.error}</span>}
      </div>
    </section>
  );
}

function KnowledgeCard({ project, onSaved }: { project: ProjectSettings; onSaved: (i: SettingsInfo) => void }) {
  const [tick, setTick] = useState(0);
  const info = useApi<BriefInfo>(`/api/p/${encodeURIComponent(project.id)}/board/brief`, tick);
  const [notes, setNotes] = useState('');
  const [lessons, setLessons] = useState('');
  const [state, setState] = useState<{ busy?: boolean; error?: string; saved?: boolean }>({});
  const [showMap, setShowMap] = useState(false);
  const b = info.data;
  useEffect(() => {
    if (!b) return;
    setNotes(b.notes);
    setLessons(b.lessons.map((l) => l.text).join('\n'));
  }, [b]);
  const k = project.knowledge;
  const enabled = k === false ? false : typeof k === 'object' && k !== null ? obj(k).enabled !== false : true;
  const summary = typeof k === 'object' && k !== null && obj(k).summary === true;

  const setFlags = async (en: boolean, sum: boolean) => {
    setState({ busy: true });
    try {
      onSaved(await api<SettingsInfo>(`/api/settings/projects/${project.id}`, { method: 'PUT', json: { knowledge: { enabled: en, summary: sum } } }));
      setState({});
      setTick((t) => t + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const run = async (url: string, json?: unknown) => {
    setState({ busy: true });
    try {
      await api<BriefInfo>(url, { method: 'POST', json });
      setState({ saved: Boolean(json) });
      setTick((t) => t + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const base = `/api/p/${encodeURIComponent(project.id)}/board/brief`;
  const dirty = Boolean(b) && (notes !== b?.notes || lessons !== b?.lessons.map((l) => l.text).join('\n'));

  return (
    <section className="card">
      <div className="card-title">Знания проекта</div>
      <p className="muted small">
        Справка о репозитории в начале каждой сессии агента и куратора: структура, сборка и проверки, правила, уроки прошлых задач — чтобы агенты не
        исследовали проект заново. Только чтение, ничего не запускает.
      </p>
      <Toggle
        checked={enabled}
        onChange={(v) => void setFlags(v, summary)}
        label="Знания проекта в промптах"
        hint="по умолчанию включено"
      />
      {enabled && (
        <Toggle
          checked={summary}
          onChange={(v) => void setFlags(enabled, v)}
          label="Короткая выжимка дешёвой моделью"
          hint="маршрутизатор, до 600 токенов, после смены структуры"
        />
      )}
      {info.error && <div className="small muted">не подключено: {info.error}</div>}
      {b && enabled && (
        <>
          <div className="settings-inline">
            <button
              type="button"
              className="btn small ghost"
              onClick={() => setShowMap((x) => !x)}
            >
              {showMap ? 'Скрыть карту' : 'Показать карту'}
            </button>
            <button
              type="button"
              className="btn small ghost"
              disabled={state.busy}
              onClick={() => void run(`${base}/refresh`)}
            >
              Пересобрать
            </button>
            <span className="small muted">
              ~{Math.ceil(b.chars / 3)} токенов{b.generatedAt ? ` · собрана ${new Date(b.generatedAt).toLocaleString('ru-RU')}` : ' · соберётся с первой сессией'}
            </span>
          </div>
          {showMap && <pre className="settings-brief-map">{b.summary ? `${b.summary}\n\n${b.map}` : b.map || 'Карта ещё не собрана.'}</pre>}
          <Field
            label="Заметки владельца"
            hint="что агенту важно знать о проекте сверх карты"
            wide
          >
            <textarea
              rows={4}
              value={notes}
              onChange={(e) => {
                setState({});
                setNotes(e.target.value);
              }}
            />
          </Field>
          <Field
            label={`Уроки прошлых задач (${b.lessons.length}/${b.lessonsCap})`}
            hint="по одному в строке; агенты добавляют свои в отчёте, после возврата задачи урок пишется сам; повтор поднимает вес, уходят сначала лёгкие и старые"
            wide
          >
            <textarea
              rows={5}
              value={lessons}
              onChange={(e) => {
                setState({});
                setLessons(e.target.value);
              }}
            />
          </Field>
          {b.lessons.some((l) => l.source || (l.weight ?? 0) > 1) && (
            <ul className="small lesson-sources">
              {b.lessons
                .filter((l) => l.source || (l.weight ?? 0) > 1)
                .map((l, i) => (
                  <li key={i}>
                    {l.source && <span className="chip tiny muted">{l.source}</span>}
                    {(l.weight ?? 0) > 1 && <span className="chip tiny warn">×{l.weight}</span>} {l.text}
                  </li>
                ))}
            </ul>
          )}
          <div className="settings-inline">
            <button
              type="button"
              className="btn small"
              disabled={state.busy || !dirty}
              onClick={() =>
                void run(base, {
                  notes,
                  lessons: lessons
                    .split('\n')
                    .map((x) => x.trim())
                    .filter(Boolean),
                })
              }
            >
              Сохранить знания
            </button>
            {state.saved && !dirty && <span className="small muted">Сохранено · с новых сессий</span>}
          </div>
        </>
      )}
      {state.error && <div className="small error-text">{state.error}</div>}
    </section>
  );
}
