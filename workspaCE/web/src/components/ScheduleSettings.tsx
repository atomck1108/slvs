import { useEffect, useState } from 'react';
import type { ProjectSettings, ScheduleInfo, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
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
      setTick((t) => t + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const i = info.data;
  const skipList = d.skip ?? ['S'];
  const toggleSkip = (size: string, on: boolean) => set('skip', on ? [...new Set([...skipList, size])] : skipList.filter((x) => x !== size));
  return (
    <section className="card">
      <div className="card-title">Очередь задач</div>
      <p className="muted small">
        Задачи с общими файлами не идут параллельно: ждущая показывает «ждёт #N: пересекаются файлы …» и стартует, когда та вольётся. Маленькие задачи могут
        идти без Planning, а ждущие — планировать заранее, пока места заняты.
      </p>
      <Toggle
        checked={d.avoidOverlap}
        onChange={(v) => set('avoidOverlap', v)}
        label="Не запускать параллельно задачи с общими файлами"
        hint="только меняет порядок очереди"
      />
      <div className="settings-grid">
        <Field
          label="Агентов одновременно"
          hint={`Потолок работающих агентов этого проекта; пусто — общий (${i?.maxParallelDefault ?? 3}). Каждая задача копирует кэш сборки — на тесном диске ставьте 1`}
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
          label="Пересечение"
          hint="file — общий файл; dir — файлы одной папки"
        >
          <select
            value={d.strictness}
            onChange={(e) => set('strictness', e.target.value)}
          >
            <option value="file">файл (file)</option>
            <option value="dir">папка (dir)</option>
          </select>
        </Field>
        <Field
          label="Ждать не дольше, мин"
          hint="дальше — запуск с предупреждением; конфликты разрешит синхронизация с базой"
        >
          <input
            type="number"
            min={1}
            value={d.maxWait}
            onChange={(e) => set('maxWait', e.target.value)}
          />
        </Field>
        <Field
          label="Слотов предпланирования"
          hint="Planning ждущих задач сверх maxParallel (0 — нет)"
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
        <span className="small">Без Planning:</span>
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
        {!d.skip && <span className="small muted">по умолчанию</span>}
      </div>
      {i && !d.skip && !i.gateHasChecks && (
        <p className="small muted">У ворот качества нет проверок — по умолчанию план остаётся и у S. Отметьте явно, чтобы пропускать.</p>
      )}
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
      {i && i.sizes.length > 0 && (
        <table className="sched-sizes small">
          <thead>
            <tr>
              <th>Размер</th>
              <th>Задач</th>
              <th>Done</th>
              <th>Возвратов</th>
              <th>Мин</th>
            </tr>
          </thead>
          <tbody>
            {i.sizes.map((r) => (
              <tr key={`${r.size}-${r.skippedPlanning}`}>
                <td>
                  {r.size}
                  {r.skippedPlanning ? ' без Planning' : ''}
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
