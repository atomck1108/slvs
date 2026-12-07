import { useEffect, useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useBothub } from '../desk.ts';
import { formatTokens } from '../format.ts';
import { Field, Toggle } from './SettingsView.tsx';
import './BoardMetrics.css';
import './Efficiency.css';

/**
 * Экономия вызовов (`board/efficiency/`): сколько вызовов инструментов ушло впустую — повторы без
 * правок, цепочки простых команд shell, чтения по одному там, где можно было вместе. По транскриптам
 * Claude Code; по моделям и провайдерам, на странице задачи — по задаче.
 */

export interface EffStats {
  responses: number;
  toolResponses: number;
  single: number;
  calls: number;
  turns: number;
  repeats: number;
  bashChain: number;
  serial: number;
  wasted: number;
  wholeReads: number;
  bigOutputs: number;
  bigOutputTokens: number;
  tokens: number;
  wastedTokens: number;
  multi: number;
  cost: number;
  wastedCost: number;
  unpriced: number;
  noParallel: boolean;
  callsPerResponse: number;
  singleShare: number;
  wastedShare: number;
}

interface Example {
  kind: 'repeat' | 'bashChain' | 'serial';
  what: string;
}

interface ProjectEff {
  days: number;
  nudges: boolean;
  total: EffStats;
  models: (EffStats & { model: string })[];
  providers: (EffStats & { provider: string })[];
  tasks: (EffStats & { task: string; number: number; title: string })[];
  curator: EffStats | null;
  examples: Example[];
}

interface TaskEff {
  total: EffStats;
  models: (EffStats & { model: string })[];
  examples: Example[];
  nudges: { at: string; text: string }[];
}

const KIND: Record<string, string> = { repeat: 'повтор', bashChain: 'цепочка shell', serial: 'по одному' };
const PROVIDER: Record<string, string> = { claude: 'Claude', openai: 'OpenAI', gemini: 'Gemini', cursor: 'Cursor', bothub: 'Bothub', qwen: 'Qwen', grok: 'Grok', kimi: 'Kimi', other: 'другие' };

const pct = (v: number) => `${Math.round(v * 100)}%`;
const money = (s: EffStats) => (s.unpriced === s.responses ? '—' : `$${s.wastedCost.toFixed(2)}`);

function Breakdown({ s }: { s: EffStats }) {
  return (
    <span className="muted">
      повторов {s.repeats}, цепочек shell {s.bashChain}, по одному {s.serial}
    </span>
  );
}

function Row({ name, s, title }: { name: string; s: EffStats; title?: string }) {
  return (
    <tr>
      <td
        className="mx-model"
        title={title}
      >
        {s.noParallel ? `${name} ∦` : name}
      </td>
      <td>{s.calls}</td>
      <td title="вызовов на ответ с вызовами">{s.callsPerResponse.toFixed(2)}</td>
      <td title="ответов ровно с одним вызовом">{pct(s.singleShare)}</td>
      <td title={`повторов ${s.repeats}, цепочек shell ${s.bashChain}, по одному ${s.serial}`}>
        {s.wasted} <span className="muted">({pct(s.wastedShare)})</span>
      </td>
      <td>{formatTokens(s.wastedTokens)}</td>
      <td>{money(s)}</td>
    </tr>
  );
}

function Table({ rows }: { rows: { key: string; name: string; s: EffStats; title?: string }[] }) {
  const bothub = useBothub();
  return (
    <div className="mx-scroll">
      <table className="mx-table small">
        <thead>
          <tr>
            <th>Кто</th>
            <th>Вызовов</th>
            <th title="вызовов на ответ модели">На ответ</th>
            <th title="доля ответов с одним вызовом">Одиночных</th>
            <th title="лишних вызовов — оценка сверху">Лишних</th>
            <th title="≈ токенов ходов, ушедших на лишние вызовы">Токенов</th>
            <th title={bothub ? 'по «Ценам моделей», у BotHub — с поправкой на настоящую стоимость' : 'по «Ценам моделей»'}>Цена</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((r) => (
            <Row
              key={r.key}
              name={r.name}
              s={r.s}
              title={r.title}
            />
          ))}
        </tbody>
      </table>
      {rows.some((r) => r.s.noParallel) && (
        <p className="small muted eff-note">
          ∦ не поддерживает параллельные вызовы:{' '}
          {rows
            .filter((r) => r.s.noParallel)
            .map((r) => r.name)
            .join(', ')}{' '}
          — «по одному» не засчитывается.
        </p>
      )}
    </div>
  );
}

function Examples({ list }: { list: Example[] }) {
  if (list.length === 0) return null;
  return (
    <ul className="mx-legend small eff-examples">
      {list.map((e, i) => (
        <li key={i}>
          <span className="muted">{KIND[e.kind] ?? e.kind}:</span> <code>{e.what}</code>
        </li>
      ))}
    </ul>
  );
}

/** Раздел «Статистики доски». */
export function EfficiencySection({ projectId, days }: { projectId: string; days: number }) {
  const { data, error } = useApi<ProjectEff>(`/api/p/${encodeURIComponent(projectId)}/board/efficiency?days=${days}`);
  return (
    <>
      <h3 className="mx-h">Экономия вызовов</h3>
      {error && <p className="small muted">{error}</p>}
      {data && data.total.calls === 0 && <p className="small muted">Вызовов инструментов за срок нет.</p>}
      {data && data.total.calls > 0 && (
        <>
          <p className="small">
            Вызовов <b>{data.total.calls}</b>, {data.total.callsPerResponse.toFixed(2)} на ответ · лишних ≈ <b>{data.total.wasted}</b> ({pct(data.total.wastedShare)}) ·{' '}
            {formatTokens(data.total.wastedTokens)} токенов{data.total.unpriced < data.total.responses ? `, ${money(data.total)}` : ''}
            <br />
            <Breakdown s={data.total} />
            {data.total.wholeReads > 0 && <span className="muted"> · больших файлов целиком {data.total.wholeReads}</span>}
            {data.total.bigOutputs > 0 && (
              <span className="muted">
                {' '}
                · больших выводов {data.total.bigOutputs} (≈ {formatTokens(data.total.bigOutputTokens)} токенов)
              </span>
            )}
          </p>
          {data.providers.length > 1 && (
            <Table rows={data.providers.map((p) => ({ key: p.provider, name: PROVIDER[p.provider] ?? p.provider, s: p }))} />
          )}
          <Table rows={data.models.map((m) => ({ key: m.model, name: m.model, s: m }))} />
          {(data.tasks.length > 0 || data.curator) && (
            <Table
              rows={[
                ...data.tasks.filter((t) => t.wasted > 0).slice(0, 10).map((t) => ({ key: t.task, name: `#${t.number} ${t.title}`, s: t, title: t.title })),
                ...(data.curator ? [{ key: 'curator', name: 'куратор', s: data.curator }] : []),
              ]}
            />
          )}
          <Examples list={data.examples} />
          <p className="muted small">
            Оценка сверху: часть чтений по одному зависит от прошлого результата. Модели, которые не отправляют вызовы вместе, за «по одному» не
            считаются. Подсказки агентам {data.nudges ? 'включены' : 'выключены'} (настройки проекта).
          </p>
        </>
      )}
    </>
  );
}

/** Карточка на странице задачи. */
export function TaskEfficiencyCard({ projectId, taskId, tick }: { projectId: string; taskId: string; tick: number }) {
  const { data } = useApi<TaskEff>(`/api/p/${encodeURIComponent(projectId)}/board/tasks/${encodeURIComponent(taskId)}/efficiency`, tick);
  if (!data || data.total.calls === 0) return null;
  const t = data.total;
  return (
    <section className="card">
      <div className="card-title">Экономия вызовов</div>
      <p className="small">
        Вызовов {t.calls}, {t.callsPerResponse.toFixed(2)} на ответ, одиночных ответов {pct(t.singleShare)} · лишних ≈ <b>{t.wasted}</b> ({pct(t.wastedShare)}),{' '}
        {formatTokens(t.wastedTokens)} токенов{t.unpriced < t.responses ? `, ${money(t)}` : ''}
      </p>
      <p className="small">
        <Breakdown s={t} />
        {t.bigOutputs > 0 && <span className="muted"> · больших выводов {t.bigOutputs}</span>}
      </p>
      {data.models.length > 1 && <Table rows={data.models.map((m) => ({ key: m.model, name: m.model, s: m }))} />}
      {data.models.length === 1 && data.models[0].noParallel && <p className="small muted">{data.models[0].model}: не поддерживает параллельные вызовы — «по одному» не засчитывается.</p>}
      <Examples list={data.examples} />
      {data.nudges.length > 0 && (
        <p className="small muted">
          Подсказок агенту: {data.nudges.length}, последняя — {data.nudges[data.nudges.length - 1].text.replace('[панель] Экономия вызовов: ', '')}
        </p>
      )}
    </section>
  );
}

const obj = (v: unknown): Record<string, unknown> => (v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : {});

/** Настройки проекта: подсказки на лету и усиленные подсказки по моделям. */
export function EfficiencySettingsCard({ project, onSaved }: { project: ProjectSettings; onSaved: (i: SettingsInfo) => void }) {
  const init = () => ({
    nudges: project.efficiencyNudges !== false,
    overrides: Object.entries(obj(project.efficiencyPromptOverrides))
      .map(([k, v]) => `${k}: ${String(v)}`)
      .join('\n'),
  });
  const [d, setD] = useState(init);
  const [state, setState] = useState<{ busy?: boolean; error?: string; saved?: boolean }>({});
  useEffect(() => setD(init()), [project.id, project.efficiencyNudges, JSON.stringify(project.efficiencyPromptOverrides)]); // eslint-disable-line react-hooks/exhaustive-deps
  const dirty = JSON.stringify(d) !== JSON.stringify(init());
  const save = async () => {
    setState({ busy: true });
    const overrides: Record<string, string> = {};
    for (const line of d.overrides.split('\n')) {
      const i = line.indexOf(':');
      if (i > 0 && line.slice(i + 1).trim()) overrides[line.slice(0, i).trim()] = line.slice(i + 1).trim();
    }
    try {
      onSaved(
        await api<SettingsInfo>(`/api/settings/projects/${project.id}`, {
          method: 'PUT',
          json: { efficiencyNudges: d.nudges, efficiencyPromptOverrides: Object.keys(overrides).length ? overrides : null },
        }),
      );
      setState({ saved: true });
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  return (
    <section className="card">
      <div className="card-title">Экономия вызовов</div>
      <p className="muted small">
        Агентам и куратору в системном промпте — короткие правила: независимые вызовы вместе, команды shell одной строкой, без перечитывания. Статистика —
        в «Статистике доски» и на странице задачи.
      </p>
      <Toggle
        checked={d.nudges}
        onChange={(v) => {
          setState({});
          setD((x) => ({ ...x, nudges: v }));
        }}
        label="Подсказки на лету"
        hint="агент повторяет вызовы или читает по одному — одна строка в следующее сообщение панели, не чаще раза в 5 ходов"
      />
      <Field
        label="Усиленная подсказка для моделей"
        hint="строка — «шаблон модели: текст» (шаблон как в «Ценах моделей»); с нового запуска сессии"
      >
        <textarea
          rows={3}
          placeholder={'*gpt*: Все независимые чтения — одним ответом.'}
          value={d.overrides}
          onChange={(e) => {
            setState({});
            setD((x) => ({ ...x, overrides: e.target.value }));
          }}
        />
      </Field>
      <div className="settings-inline">
        <button
          className="btn small"
          disabled={!dirty || state.busy}
          onClick={save}
        >
          Сохранить
        </button>
        {state.saved && <span className="small muted">Сохранено</span>}
        {state.error && <span className="small error-text">{state.error}</span>}
      </div>
    </section>
  );
}
