import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../api.ts';
import { useDesk } from '../desk.ts';
import { formatDuration } from '../format.ts';
import { fmtDate, t, tMap } from '../i18n/index.ts';
import { rub, usd } from './Budget.tsx';
import { CardFold } from './CardFold.tsx';
import './Budget.css';

/** Отчёт за сутки (`board/digest.rs`): история, просмотр, «Отчёт сейчас». */

interface Item {
  task: string;
  number: number;
  title: string;
  reason?: string;
  cost: number;
  ms?: number;
  budget?: number;
}

interface ProjectDigest {
  id: string;
  name: string;
  done: Item[];
  failed: Item[];
  stuck: Item[];
  waited: Item[];
  pending: string[];
  spent: number;
  exact: number;
  curator: number;
  byModel: { model: string; cost: number; tokens: number; turns: number }[];
  top: Item[];
  overBudget: Item[];
  wakes: Record<string, number>;
  cache: { task: string | null; number: number; title: string; session: string; turns: number; ratio: number }[];
}

export interface Digest {
  id: string;
  at: string;
  day: string;
  auto: boolean;
  projects: ProjectDigest[];
  spent: number;
  usdRub: number | null;
  short: string;
}

const WAKE: Record<string, string> = tMap({ auto: 'stats.metrics.wake.auto', event: 'stats.metrics.wake.event', owner: 'stats.metrics.wake.owner', other: 'stats.digest.wakeOther' });

const when = (iso: string) => fmtDate(iso, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });

const name = (i: Item) => `${i.number ? `#${i.number} ` : ''}${i.title || i.task}`;

function List({ title, items, render }: { title: string; items: Item[]; render: (i: Item) => string }) {
  if (items.length === 0) return null;
  return (
    <>
      <p className="small">
        <b>{title}</b> ({items.length})
      </p>
      <ul className="small">
        {items.map((i) => (
          <li key={i.task}>{render(i)}</li>
        ))}
      </ul>
    </>
  );
}

function ProjectView({ p, rate }: { p: ProjectDigest; rate: number | null }) {
  const quiet = p.done.length + p.failed.length + p.stuck.length + p.waited.length + p.pending.length === 0 && p.spent === 0;
  return (
    <div className="dg-project">
      <h4>
        {p.name} · {usd(p.spent)}
        <span className="muted small">{rub(p.spent, rate)}</span>
      </h4>
      {quiet && <p className="muted small">{t('stats.digest.quiet')}</p>}
      <List
        title={t('stats.digest.done')}
        items={p.done}
        render={(i) => `${name(i)} — ${usd(i.cost)}`}
      />
      <List
        title={t('stats.digest.failed')}
        items={p.failed}
        render={(i) => `${name(i)}: ${i.reason ?? ''}`}
      />
      <List
        title={t('stats.digest.stuck')}
        items={p.stuck}
        render={(i) => `${name(i)}: ${i.reason ?? ''}`}
      />
      <List
        title={t('stats.digest.waited')}
        items={p.waited}
        render={(i) => `${name(i)} — ${formatDuration(i.ms ?? 0)}`}
      />
      {p.pending.length > 0 && (
        <>
          <p className="small">
            <b>{t('stats.digest.pending')}</b> ({p.pending.length})
          </p>
          <ul className="small">
            {p.pending.map((x) => (
              <li key={x}>{x}</li>
            ))}
          </ul>
        </>
      )}
      <List
        title={t('stats.digest.top')}
        items={p.top}
        render={(i) => `${name(i)} — ${usd(i.cost)}`}
      />
      {p.byModel.length > 0 && (
        <p className="small">
          <b>{t('stats.digest.byModel')}</b> {p.byModel.map((m) => `${m.model} ${usd(m.cost)}`).join(' · ')}
          {p.curator > 0 && <span className="muted"> · {t('stats.digest.ofCurator', { sum: usd(p.curator) })}</span>}
          {p.exact > 0 && <span className="muted"> · {t('stats.digest.exactRest', { sum: usd(p.exact) })}</span>}
        </p>
      )}
      <List
        title={t('stats.digest.overBudget')}
        items={p.overBudget}
        render={(i) => t('stats.digest.costOfBudget', { name: name(i), cost: usd(i.cost), budget: usd(i.budget ?? 0) })}
      />
      {Object.keys(p.wakes).length > 0 && (
        <p className="small">
          <b>{t('stats.digest.wakes')}</b>{' '}
          {Object.entries(p.wakes)
            .map(([k, n]) => `${WAKE[k] ?? k} ${n}`)
            .join(' · ')}
        </p>
      )}
      {p.cache.length > 0 && (
        <p className="small dg-warn">
          {t('stats.digest.cacheBroken', { list: p.cache.map((c) => `${c.task ? `#${c.number} ${c.title}` : t('stats.eff.curator')} (${Math.round(c.ratio * 100)}%)`).join(', ') })}
        </p>
      )}
    </div>
  );
}

export function DigestsCard() {
  const [tick, setTick] = useState(0);
  const res = useApi<{ digests: Digest[]; settings: { enabled: boolean; time: string }; usdRub: number | null }>('/api/digests', tick);
  const { notify } = useDesk();
  const [open, setOpen] = useState<string | null>(() => new URLSearchParams(location.hash.split('?')[1] ?? '').get('digest'));
  const [busy, setBusy] = useState(false);
  const list = res.data?.digests ?? [];
  useEffect(() => {
    if (!open && list[0]) setOpen(list[0].id);
  }, [open, list]);
  const now = async () => {
    setBusy(true);
    try {
      const d = await api<Digest>('/api/digests/now', { method: 'POST' });
      setOpen(d.id);
      setTick((n) => n + 1);
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };
  const cur = list.find((d) => d.id === open) ?? null;
  return (
    <CardFold
      title={t('stats.digest.title')}
      hint={list[0] ? when(list[0].at) : undefined}
      defaultOpen={Boolean(new URLSearchParams(location.hash.split('?')[1] ?? '').get('digest'))}
    >
      <p className="muted small">
        {res.data?.settings.enabled ? t('stats.digest.daily', { time: res.data.settings.time }) : t('stats.digest.scheduleOff')} {t('stats.digest.cardNote')}
      </p>
      <button
        className="btn small primary"
        disabled={busy}
        onClick={() => void now()}
      >
        {t('stats.digest.now')}
      </button>
      {list.length === 0 && <p className="muted small">{t('stats.digest.none')}</p>}
      {cur && (
        <>
          <p className="small">
            <b>{when(cur.at)}</b> · {cur.short}
          </p>
          {cur.projects.map((p) => (
            <ProjectView
              key={p.id}
              p={p}
              rate={cur.usdRub}
            />
          ))}
        </>
      )}
      {list.length > 1 && (
        <ul className="dg-list">
          {list.map((d) => (
            <li key={d.id}>
              <button
                className={`dg-row${d.id === open ? ' on' : ''}`}
                onClick={() => setOpen(d.id)}
              >
                <span className="small">{when(d.at)}</span>
                <span className="muted small">{d.short}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </CardFold>
  );
}
