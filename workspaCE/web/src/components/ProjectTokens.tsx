import { useEffect, useState } from 'react';
import type { ModelEntry, ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { dateFormat, t } from '../i18n/index.ts';
import { Field, Toggle } from './SettingsView.tsx';

/**
 * Разделы страницы «Настройки проекта», которые берегут токены: модель по фазам задачи, пробуждение
 * куратора по событиям доски и «Знания проекта» (справка о репозитории в промптах агентов, заметки
 * владельца, уроки). Сохраняются сразу и действуют без перезапуска (с новых сессий агентов).
 */

type Phase = 'planning' | 'running' | 'review';
const phases = (): [Phase, string, string][] => [
  ['planning', 'Planning', t('integrations.tokens.phasePlanning')],
  ['running', 'Running', t('integrations.tokens.phaseRunning')],
  ['review', 'Review', t('integrations.tokens.phaseReview')],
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
    wakeMode: wake.mode === 'all' ? 'all' : 'actionable',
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
          curatorWake: { debounceSeconds: Math.max(0, Math.round(Number(d.debounce) || 0)), fallbackMinutes: Math.max(0, Number(d.fallback) || 0), mode: d.wakeMode },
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
      <div className="card-title">{t('integrations.tokens.phaseTitle')}</div>
      <p className="muted small">
        {t('integrations.tokens.phaseIntro')}
      </p>
      <div className="settings-grid">
        {phases().map(([k, label, hint]) => (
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
          <option value="auto">{t('integrations.tokens.asBefore')}</option>
          <option value="router">{t('integrations.tokens.router')}</option>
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
          label={t('integrations.tokens.debounce')}
          hint={t('integrations.tokens.debounceHint')}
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
          label={t('integrations.tokens.fallback')}
          hint={t('integrations.tokens.fallbackHint')}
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
        <Field
          label={t('integrations.tokens.wakeMode')}
          hint={t('integrations.tokens.wakeModeHint')}
        >
          <select
            value={d.wakeMode}
            onChange={(e) => {
              setState({});
              setD((x) => ({ ...x, wakeMode: e.target.value === 'all' ? 'all' : 'actionable' }));
            }}
          >
            <option value="actionable">{t('integrations.tokens.wakeActionable')}</option>
            <option value="all">{t('integrations.tokens.wakeAll')}</option>
          </select>
        </Field>
      </div>
      <div className="settings-inline">
        <button
          type="button"
          className="btn small"
          disabled={state.busy || !dirty}
          onClick={() => void save()}
        >
          {state.busy ? t('common.saving') : t('common.save')}
        </button>
        {state.saved && !dirty && <span className="small muted">{t('integrations.tokens.savedNow')}</span>}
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
      setTick((n) => n + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const run = async (url: string, json?: unknown) => {
    setState({ busy: true });
    try {
      await api<BriefInfo>(url, { method: 'POST', json });
      setState({ saved: Boolean(json) });
      setTick((n) => n + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const base = `/api/p/${encodeURIComponent(project.id)}/board/brief`;
  const dirty = Boolean(b) && (notes !== b?.notes || lessons !== b?.lessons.map((l) => l.text).join('\n'));

  return (
    <section className="card">
      <div className="card-title">{t('integrations.tokens.knowledgeTitle')}</div>
      <p className="muted small">
        {t('integrations.tokens.knowledgeIntro')}
      </p>
      <Toggle
        checked={enabled}
        onChange={(v) => void setFlags(v, summary)}
        label={t('integrations.tokens.inPrompts')}
        hint={t('integrations.tokens.inPromptsHint')}
      />
      {enabled && (
        <Toggle
          checked={summary}
          onChange={(v) => void setFlags(enabled, v)}
          label={t('integrations.tokens.summaryLabel')}
          hint={t('integrations.tokens.summaryHint')}
        />
      )}
      {info.error && <div className="small muted">{t('integrations.tokens.notConnected', { error: info.error })}</div>}
      {b && enabled && (
        <>
          <div className="settings-inline">
            <button
              type="button"
              className="btn small ghost"
              onClick={() => setShowMap((x) => !x)}
            >
              {showMap ? t('integrations.tokens.hideMap') : t('integrations.tokens.showMap')}
            </button>
            <button
              type="button"
              className="btn small ghost"
              disabled={state.busy}
              onClick={() => void run(`${base}/refresh`)}
            >
              {t('integrations.codeGraph.rebuild')}
            </button>
            <span className="small muted">
              {t('integrations.tokens.tokens', { n: Math.ceil(b.chars / 3) })}
              {b.generatedAt
                ? t('integrations.tokens.generated', { when: dateFormat({ dateStyle: 'medium', timeStyle: 'short' }).format(new Date(b.generatedAt)) })
                : t('integrations.tokens.generatedLater')}
            </span>
          </div>
          {showMap && <pre className="settings-brief-map">{b.summary ? `${b.summary}\n\n${b.map}` : b.map || t('integrations.tokens.noMap')}</pre>}
          <Field
            label={t('integrations.tokens.notes')}
            hint={t('integrations.tokens.notesHint')}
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
            label={t('integrations.tokens.lessons', { n: b.lessons.length, cap: b.lessonsCap })}
            hint={t('integrations.tokens.lessonsHint')}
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
              {t('integrations.tokens.saveKnowledge')}
            </button>
            {state.saved && !dirty && <span className="small muted">{t('integrations.tokens.savedSessions')}</span>}
          </div>
        </>
      )}
      {state.error && <div className="small error-text">{state.error}</div>}
    </section>
  );
}
