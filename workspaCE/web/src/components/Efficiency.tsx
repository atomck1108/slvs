import { useEffect, useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useBothub } from '../desk.ts';
import { formatTokens } from '../format.ts';
import { t, tMap } from '../i18n/index.ts';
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

const KIND: Record<string, string> = tMap({ repeat: 'stats.eff.kind.repeat', bashChain: 'stats.eff.kind.bashChain', serial: 'stats.eff.kind.serial' });
const PROVIDER: Record<string, string> = {
  claude: 'Claude',
  openai: 'OpenAI',
  gemini: 'Gemini',
  cursor: 'Cursor',
  bothub: 'Bothub',
  qwen: 'Qwen',
  grok: 'Grok',
  kimi: 'Kimi',
  get other() {
    return t('stats.eff.provider.other');
  },
};

const pct = (v: number) => `${Math.round(v * 100)}%`;
const money = (s: EffStats) => (s.unpriced === s.responses ? '—' : `$${s.wastedCost.toFixed(2)}`);

function Breakdown({ s }: { s: EffStats }) {
  return (
    <span className="muted">
      {t('stats.eff.breakdown', { repeats: s.repeats, chain: s.bashChain, serial: s.serial })}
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
      <td title={t('stats.eff.perResponseTip')}>{s.callsPerResponse.toFixed(2)}</td>
      <td title={t('stats.eff.singleTip')}>{pct(s.singleShare)}</td>
      <td title={t('stats.eff.breakdown', { repeats: s.repeats, chain: s.bashChain, serial: s.serial })}>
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
            <th>{t('stats.eff.col.who')}</th>
            <th>{t('stats.eff.col.calls')}</th>
            <th title={t('stats.eff.col.perResponseTip')}>{t('stats.eff.col.perResponse')}</th>
            <th title={t('stats.eff.col.singleTip')}>{t('stats.eff.col.single')}</th>
            <th title={t('stats.eff.col.wastedTip')}>{t('stats.eff.col.wasted')}</th>
            <th title={t('stats.eff.col.tokensTip')}>{t('stats.eff.col.tokens')}</th>
            <th title={bothub ? t('stats.eff.col.priceTipBothub') : t('stats.eff.col.priceTip')}>{t('stats.eff.col.price')}</th>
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
          {t('stats.eff.noParallel', {
            names: rows
              .filter((r) => r.s.noParallel)
              .map((r) => r.name)
              .join(', '),
          })}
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
      <h3 className="mx-h">{t('stats.eff.title')}</h3>
      {error && <p className="small muted">{error}</p>}
      {data && data.total.calls === 0 && <p className="small muted">{t('stats.eff.none')}</p>}
      {data && data.total.calls > 0 && (
        <>
          <p className="small">
            {t('stats.eff.calls')} <b>{data.total.calls}</b>, {t('stats.eff.perResponse', { n: data.total.callsPerResponse.toFixed(2) })} · {t('stats.eff.wastedApprox')} <b>{data.total.wasted}</b> ({pct(data.total.wastedShare)}) ·{' '}
            {t('stats.eff.tokensN', { n: formatTokens(data.total.wastedTokens) })}{data.total.unpriced < data.total.responses ? `, ${money(data.total)}` : ''}
            <br />
            <Breakdown s={data.total} />
            {data.total.wholeReads > 0 && <span className="muted"> · {t('stats.eff.wholeReads', { n: data.total.wholeReads })}</span>}
            {data.total.bigOutputs > 0 && (
              <span className="muted">
                {' '}
                · {t('stats.eff.bigOutputsTokens', { n: data.total.bigOutputs, tokens: formatTokens(data.total.bigOutputTokens) })}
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
                ...data.tasks.filter((x) => x.wasted > 0).slice(0, 10).map((x) => ({ key: x.task, name: `#${x.number} ${x.title}`, s: x, title: x.title })),
                ...(data.curator ? [{ key: 'curator', name: t('stats.eff.curator'), s: data.curator }] : []),
              ]}
            />
          )}
          <Examples list={data.examples} />
          <p className="muted small">
            {t('stats.eff.note', { nudges: data.nudges ? t('stats.eff.nudgesOn') : t('stats.eff.nudgesOff') })}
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
  const tot = data.total;
  const lastNudge = (data.nudges[data.nudges.length - 1]?.text ?? '').replace('[панель] Экономия вызовов: ', ''); // i18n-ok: prefix of the server text
  return (
    <section className="card">
      <div className="card-title">{t('stats.eff.title')}</div>
      <p className="small">
        {t('stats.eff.calls')} {tot.calls}, {t('stats.eff.perResponse', { n: tot.callsPerResponse.toFixed(2) })}, {t('stats.eff.singles', { pct: pct(tot.singleShare) })} · {t('stats.eff.wastedApprox')} <b>{tot.wasted}</b> ({pct(tot.wastedShare)}),{' '}
        {t('stats.eff.tokensN', { n: formatTokens(tot.wastedTokens) })}{tot.unpriced < tot.responses ? `, ${money(tot)}` : ''}
      </p>
      <p className="small">
        <Breakdown s={tot} />
        {tot.bigOutputs > 0 && <span className="muted"> · {t('stats.eff.bigOutputs', { n: tot.bigOutputs })}</span>}
      </p>
      {data.models.length > 1 && <Table rows={data.models.map((m) => ({ key: m.model, name: m.model, s: m }))} />}
      {data.models.length === 1 && data.models[0].noParallel && <p className="small muted">{t('stats.eff.noParallel', { names: data.models[0].model })}</p>}
      <Examples list={data.examples} />
      {data.nudges.length > 0 && (
        <p className="small muted">
          {t('stats.eff.nudgesLast', { n: data.nudges.length, text: lastNudge })}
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
      <div className="card-title">{t('stats.eff.title')}</div>
      <p className="muted small">{t('stats.eff.settingsIntro')}</p>
      <Toggle
        checked={d.nudges}
        onChange={(v) => {
          setState({});
          setD((x) => ({ ...x, nudges: v }));
        }}
        label={t('stats.eff.nudgesLabel')}
        hint={t('stats.eff.nudgesHint')}
      />
      <Field
        label={t('stats.eff.overrideLabel')}
        hint={t('stats.eff.overrideHint')}
      >
        <textarea
          rows={3}
          placeholder={t('stats.eff.overridePlaceholder')}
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
          {t('common.save')}
        </button>
        {state.saved && <span className="small muted">{t('common.saved')}</span>}
        {state.error && <span className="small error-text">{state.error}</span>}
      </div>
    </section>
  );
}
