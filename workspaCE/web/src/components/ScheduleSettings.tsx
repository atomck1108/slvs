import { useEffect, useState } from 'react';
import type { ProjectSettings, ScheduleInfo, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { t } from '../i18n/index.ts';
import { Field, Toggle } from './SettingsView.tsx';

/**
 * «Очередь задач» в настройках проекта (`scheduling` в записи проекта, `board/schedule.rs`):
 * пересечения файлов, пропуск Planning у маленьких задач, предпланирование. Действует сразу.
 */

const obj = (v: unknown): Record<string, unknown> => (typeof v === 'object' && v !== null ? (v as Record<string, unknown>) : {});
const pct = (x: number | null | undefined) => (typeof x === 'number' ? `${Math.round(x * 100)} %` : '—');

export function ScheduleSettingsCard({ project, onSaved }: { project: ProjectSettings; onSaved: (i: SettingsInfo) => void }) {
  const [tick, setTick] = useState(0);
  const info = useApi<ScheduleInfo>(`/api/p/${encodeURIComponent(project.id)}/board/schedule`, tick);
  const s = obj(project.scheduling);
  const init = () => ({
    avoidOverlap: s.avoidOverlap !== false,
    strictness: s.overlapStrictness === 'dir' ? 'dir' : 'file',
    maxWait: String(typeof s.maxWaitMinutes === 'number' ? s.maxWaitMinutes : 120),
    // Не задано — по умолчанию (S, только при проверках в воротах).
    skip: Array.isArray(s.skipPlanningFor) ? (s.skipPlanningFor as string[]) : null,
    prePlan: String(typeof s.prePlanSlots === 'number' ? s.prePlanSlots : 1),
    // Пусто — общий потолок панели.
    maxParallel: typeof s.maxParallel === 'number' ? String(s.maxParallel) : '',
  });
  const [d, setD] = useState(init);
  const [state, setState] = useState<{ busy?: boolean; error?: string; saved?: boolean }>({});
  useEffect(() => setD(init()), [project.id, JSON.stringify(project.scheduling)]); // eslint-disable-line react-hooks/exhaustive-deps
  const dirty = JSON.stringify(d) !== JSON.stringify(init());
  const set = <K extends keyof ReturnType<typeof init>>(k: K, v: ReturnType<typeof init>[K]) => {
    setState({});
    setD((x) => ({ ...x, [k]: v }));
  };
  const save = async () => {
    setState({ busy: true });
    try {
      const scheduling: Record<string, unknown> = {
        avoidOverlap: d.avoidOverlap,
        overlapStrictness: d.strictness,
        maxWaitMinutes: Math.max(1, Math.round(Number(d.maxWait) || 120)),
        prePlanSlots: Math.max(0, Math.min(8, Math.round(Number(d.prePlan) || 0))),
      };
      if (d.skip) scheduling.skipPlanningFor = d.skip;
      const mp = Math.round(Number(d.maxParallel));
      if (d.maxParallel.trim() && mp >= 1) scheduling.maxParallel = Math.min(32, mp);
      onSaved(await api<SettingsInfo>(`/api/settings/projects/${project.id}`, { method: 'PUT', json: { scheduling } }));
      setState({ saved: true });
      setTick((n) => n + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const i = info.data;
  const skipList = d.skip ?? ['S'];
  const toggleSkip = (size: string, on: boolean) => set('skip', on ? [...new Set([...skipList, size])] : skipList.filter((x) => x !== size));
  return (
    <section className="card">
      <div className="card-title">{t('settings.sch.title')}</div>
      <p className="muted small">
        {t('settings.sch.hint')}
      </p>
      <Toggle
        checked={d.avoidOverlap}
        onChange={(v) => set('avoidOverlap', v)}
        label={t('settings.sch.avoid')}
        hint={t('settings.sch.avoidHint')}
      />
      <div className="settings-grid">
        <Field
          label={t('settings.sch.parallel')}
          hint={t('settings.sch.parallelHint', { n: i?.maxParallelDefault ?? 3 })}
        >
          <input
            type="number"
            min={1}
            max={32}
            placeholder={String(i?.maxParallelDefault ?? 3)}
            value={d.maxParallel}
            onChange={(e) => set('maxParallel', e.target.value)}
          />
        </Field>
        <Field
          label={t('settings.sch.overlap')}
          hint={t('settings.sch.overlapHint')}
        >
          <select
            value={d.strictness}
            onChange={(e) => set('strictness', e.target.value)}
          >
            <option value="file">{t('settings.sch.file')}</option>
            <option value="dir">{t('settings.sch.dir')}</option>
          </select>
        </Field>
        <Field
          label={t('settings.sch.maxWait')}
          hint={t('settings.sch.maxWaitHint')}
        >
          <input
            type="number"
            min={1}
            value={d.maxWait}
            onChange={(e) => set('maxWait', e.target.value)}
          />
        </Field>
        <Field
          label={t('settings.sch.prePlan')}
          hint={t('settings.sch.prePlanHint')}
        >
          <input
            type="number"
            min={0}
            max={8}
            value={d.prePlan}
            onChange={(e) => set('prePlan', e.target.value)}
          />
        </Field>
      </div>
      <div className="settings-inline">
        <span className="small">{t('settings.sch.skipPlanning')}</span>
        {['S', 'M'].map((size) => (
          <label
            key={size}
            className="small"
          >
            <input
              type="checkbox"
              checked={skipList.includes(size)}
              onChange={(e) => toggleSkip(size, e.target.checked)}
            />{' '}
            {size}
          </label>
        ))}
        {!d.skip && <span className="small muted">{t('settings.sch.byDefault')}</span>}
      </div>
      {i && !d.skip && !i.gateHasChecks && (
        <p className="small muted">{t('settings.sch.noChecks')}</p>
      )}
      <div className="settings-inline">
        <button
          type="button"
          className="btn small"
          disabled={state.busy || !dirty}
          onClick={() => void save()}
        >
          {state.busy ? t('common.saving') : t('common.save')}
        </button>
        {state.saved && !dirty && <span className="small muted">{t('settings.app.saved')}</span>}
        {state.error && <span className="small error-text">{state.error}</span>}
      </div>
      {i && i.sizes.length > 0 && (
        <table className="sched-sizes small">
          <thead>
            <tr>
              <th>{t('settings.sch.size')}</th>
              <th>{t('settings.sch.tasks')}</th>
              <th>Done</th>
              <th>{t('settings.sch.returns')}</th>
              <th>{t('settings.sch.min')}</th>
            </tr>
          </thead>
          <tbody>
            {i.sizes.map((r) => (
              <tr key={`${r.size}-${r.skippedPlanning}`}>
                <td>
                  {r.size}
                  {r.skippedPlanning ? ` ${t('settings.sch.noPlanning')}` : ''}
                </td>
                <td>{r.tasks}</td>
                <td>{pct(r.successRate)}</td>
                <td>{r.avgReturns.toFixed(1)}</td>
                <td>{r.avgMinutes != null ? Math.round(r.avgMinutes) : '—'}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
