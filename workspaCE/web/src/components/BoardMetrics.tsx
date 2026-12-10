import { useEffect, useRef, useState } from 'react';
import type { AgtxTask } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { useBothub } from '../desk.ts';
import { formatCost, formatDuration, formatTokens } from '../format.ts';
import { fmtNumber, t, tMap } from '../i18n/index.ts';
import './BoardMetrics.css';
import { ReviewPrecisionSection } from './ReviewPrecision.tsx';
import { EfficiencySection } from './Efficiency.tsx';
import { SkillUsageSection } from './SkillsSettings.tsx';

/** Токены, стоимость и время ходов (`board/metrics/stats.rs::Tok`). */
export interface Tok {
  turns: number;
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
  cost: number;
  unpriced: number;
  /** Из `cost` — настоящая стоимость провайдера (BotHub), остальное — оценка по «Ценам моделей». */
  exact: number;
  exactTurns: number;
  ms: number;
}

export interface CacheWarning {
  task: string | null;
  number: number;
  title: string;
  session: string;
  turns: number;
  ratio: number;
}

export interface Times {
  work: number;
  permitCurator: number;
  owner: number;
  curator: number;
  failover: number;
  queue: number;
  idle: number;
}

export interface Returns {
  selfReview: number;
  check: number;
  review: number;
  merge: number;
}

export interface ModelStat {
  model: string;
  kind: string | null;
  tasks: number;
  finished: number;
  done: number;
  successRate: number | null;
  avgTokens: number;
  avgCost: number;
  avgMs: number;
  avgReturns: number;
  returns: number;
  tokens: Tok;
}

export interface ProjectStats {
  windows: { days: number; tokens: Tok; curator: Tok; tasks: number; done: number; returns: number }[];
  days: number;
  models: ModelStat[];
  time: Times;
  tokens: Tok;
  curator: Tok;
  curatorByWake: Record<string, Tok>;
  wakes: Record<string, number>;
  curatorShare: number;
  slowest: { task: string; number: number; title: string; phase: string; ms: number }[];
  hasData: boolean;
  cacheWarnings?: CacheWarning[];
  usdRub?: number | null;
}

export interface TaskStats {
  id: string;
  number: number;
  title: string;
  kind: string | null;
  outcome: string | null;
  tokens: Tok;
  byPhaseModel: (Tok & { phase: string; model: string })[];
  phaseMs: Record<string, number>;
  time: Times;
  returns: Returns;
  restarts: number;
  recoveries: number;
  modelSwitches: number;
  failovers: number;
  linesAdded: number;
  linesDeleted: number;
  model: string | null;
  sessions?: { session: string; turns: number; ratio: number | null; recent: number | null; low: boolean }[];
}

export const totalTok = (tok: Tok): number => tok.input + tok.output + tok.cacheRead + tok.cacheWrite;

/** Доля входа из кэша промптов: cache_read / (input + cache_read + cache_write). */
export function cacheRatio(tok: Tok): number | null {
  const all = tok.input + tok.cacheRead + tok.cacheWrite;
  return all > 0 ? tok.cacheRead / all : null;
}

const pct = (x: number | null): string => (x === null ? '—' : `${Math.round(x * 100)}%`);

function CacheLine({ tok, warnings }: { tok: Tok; warnings: number }) {
  const r = cacheRatio(tok);
  if (r === null) return null;
  return (
    <p className="small">
      {t('stats.metrics.cache')}: <b>{pct(r)}</b> {t('stats.metrics.cacheOfInput')}
      {warnings > 0 && <span className="muted"> · {t('stats.metrics.cacheWarn', { n: warnings })}</span>}
    </p>
  );
}

const PHASE: Record<string, string> = tMap({
  planning: 'stats.metrics.phase.planning',
  running: 'stats.metrics.phase.running',
  review: 'stats.metrics.phase.review',
  restart: 'stats.metrics.phase.restart',
  recover: 'stats.metrics.phase.recover',
  curator: 'stats.metrics.phase.curator',
  gate: 'stats.metrics.phase.gate',
});
const WAKE: Record<string, string> = tMap({ auto: 'stats.metrics.wake.auto', event: 'stats.metrics.wake.event', owner: 'stats.metrics.wake.owner', other: 'stats.metrics.wake.other' });
const OUTCOME: Record<string, string> = tMap({ done: 'stats.metrics.outcome.done', cancelled: 'stats.metrics.outcome.cancelled', failed: 'stats.metrics.outcome.failed' });

/** Части времени: подпись и цвет полосы. */
export const TIME_PARTS: { key: keyof Times; label: string; cls: string }[] = [
  { key: 'work', get label() { return t('stats.metrics.time.work'); }, cls: 'work' },
  { key: 'permitCurator', get label() { return t('stats.metrics.time.permitCurator'); }, cls: 'curator' },
  { key: 'owner', get label() { return t('stats.metrics.time.owner'); }, cls: 'owner' },
  { key: 'curator', get label() { return t('stats.metrics.time.curator'); }, cls: 'ask' },
  { key: 'failover', get label() { return t('stats.metrics.time.failover'); }, cls: 'failover' },
  { key: 'queue', get label() { return t('stats.metrics.time.queue'); }, cls: 'queue' },
];

function cost(tok: Tok): string {
  if (tok.turns > 0 && tok.unpriced === tok.turns) return '—';
  const how = tok.cost <= 0 ? '' : (tok.exact ?? 0) >= tok.cost - 1e-9 ? ` ${t('stats.cost.exact')}` : (tok.exact ?? 0) > 0 ? ` (${t('stats.metrics.partExact')})` : ` ${t('stats.cost.estimate')}`;
  return `${formatCost(tok.cost)}${tok.unpriced > 0 ? '+' : ''}${how}`;
}

function dur(ms: number): string {
  return ms > 0 ? formatDuration(ms) : '—';
}

function TimeBar({ time }: { time: Times }) {
  const total = TIME_PARTS.reduce((s, p) => s + time[p.key], 0);
  if (total <= 0) return <p className="muted small">{t('stats.metrics.noTime')}</p>;
  return (
    <>
      <div
        className="mx-bar"
        role="img"
        aria-label={t('stats.metrics.timeByKind')}
      >
        {TIME_PARTS.filter((p) => time[p.key] > 0).map((p) => (
          <span
            key={p.key}
            className={`mx-seg ${p.cls}`}
            style={{ flexGrow: time[p.key] }}
            title={`${p.label}: ${formatDuration(time[p.key])}`}
          />
        ))}
      </div>
      <ul className="mx-legend small">
        {TIME_PARTS.filter((p) => time[p.key] > 0).map((p) => (
          <li key={p.key}>
            <span className={`mx-dot ${p.cls}`} />
            {p.label} <b>{formatDuration(time[p.key])}</b> <span className="muted">{Math.round((time[p.key] / total) * 100)}%</span>
          </li>
        ))}
      </ul>
    </>
  );
}

function useModal() {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  return dialog;
}

/** «Статистика» проекта: итоги за 24 ч / 7 д / 30 д, модели, время, куратор, долгие этапы. */
export function ProjectStatsDialog({ projectId, onClose }: { projectId: string; onClose: () => void }) {
  const bothub = useBothub();
  const dialog = useModal();
  const [days, setDays] = useState(7);
  const res = useApi<ProjectStats>(`/api/p/${projectId}/board/metrics?days=${days}`);
  const s = res.data;
  return (
    <dialog
      ref={dialog}
      className="dialog mx-dialog"
      onClose={onClose}
    >
      <h2>{t('stats.metrics.title')}</h2>
      <a
        className="small"
        href="#/p/_spend/settings"
        onClick={onClose}
      >
        {t('stats.metrics.spendLink')}
      </a>
      {res.error && <div className="banner error">{res.error}</div>}
      {s && !s.hasData && <p className="muted">{t('stats.metrics.noData')}</p>}
      {s && s.hasData && (
        <>
          <div className="mx-tiles">
            {s.windows.map((w) => (
              <button
                key={w.days}
                className={`mx-tile${w.days === days ? ' on' : ''}`}
                onClick={() => setDays(w.days)}
                title={t('stats.metrics.windowTip')}
              >
                <span className="muted small">{w.days === 1 ? t('stats.metrics.h24') : t('stats.metrics.days', { n: w.days })}</span>
                <b>{formatTokens(totalTok(w.tokens))}</b>
                <span className="small">{cost(w.tokens)}</span>
                <span className="muted small">
                  {t('stats.metrics.windowTasks', { tasks: w.tasks, done: w.done })}
                  {w.returns > 0 ? t('stats.metrics.windowReturns', { n: w.returns }) : ''}
                </span>
              </button>
            ))}
          </div>

          <h3 className="mx-h">{t('stats.metrics.byModel')}</h3>
          {s.models.length === 0 ? (
            <p className="muted small">{t('stats.metrics.noAgentTurns')}</p>
          ) : (
            <div className="mx-scroll">
              <table className="mx-table small">
                <thead>
                  <tr>
                    <th>{t('stats.metrics.col.model')}</th>
                    <th>{t('stats.metrics.col.tasks')}</th>
                    <th title={t('stats.metrics.col.successTip')}>{t('stats.metrics.col.success')}</th>
                    <th>{t('stats.metrics.col.tokens')}</th>
                    <th>{t('stats.metrics.col.price')}</th>
                    <th title={t('stats.metrics.col.timeTip')}>{t('stats.metrics.col.time')}</th>
                    <th title={t('stats.metrics.col.returnsTip')}>{t('stats.metrics.col.returns')}</th>
                  </tr>
                </thead>
                <tbody>
                  {s.models.map((m) => (
                    <tr key={m.model}>
                      <td className="mx-model">{m.model}</td>
                      <td>{m.tasks}</td>
                      <td>{m.successRate === null ? '—' : `${Math.round(m.successRate * 100)}%`}</td>
                      <td>{formatTokens(m.avgTokens)}</td>
                      <td>{m.tokens.unpriced === m.tokens.turns ? '—' : formatCost(m.avgCost)}</td>
                      <td>{dur(m.avgMs)}</td>
                      <td>{m.returns}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
              <p className="muted small">{t('stats.metrics.avgNote', { bothub: bothub ? t('stats.metrics.avgBothub') : '' })}</p>
            </div>
          )}

          <CacheLine
            tok={s.tokens}
            warnings={s.cacheWarnings?.length ?? 0}
          />
          {(s.cacheWarnings ?? []).length > 0 && (
            <ul className="mx-legend small muted">
              {(s.cacheWarnings ?? []).map((w) => (
                <li key={w.session}>
                  {w.task ? `#${w.number} ${w.title}` : t('stats.eff.curator')}: {t('stats.metrics.cacheRecent', { pct: pct(w.ratio), n: w.turns })}
                </li>
              ))}
            </ul>
          )}
          {s.usdRub ? <p className="muted small">{t('stats.metrics.rate', { rate: s.usdRub, sum: fmtNumber(Math.round(s.tokens.cost * s.usdRub)) })}</p> : null}

          <ReviewPrecisionSection
            projectId={projectId}
            days={days}
          />

          <EfficiencySection
            projectId={projectId}
            days={days}
          />

          <SkillUsageSection
            projectId={projectId}
            days={days}
          />

          <h3 className="mx-h">{t('stats.metrics.taskTime')}</h3>
          <TimeBar time={s.time} />

          <h3 className="mx-h">{t('stats.eff.curatorTitle')}</h3>
          <p className="small">
            {t('stats.metrics.curatorLine', { tokens: formatTokens(totalTok(s.curator)), cost: cost(s.curator) })} <b>{Math.round(s.curatorShare * 100)}%</b> {t('stats.metrics.curatorShare', { n: s.curator.turns })}
          </p>
          {Object.keys(s.wakes).length > 0 && (
            <ul className="mx-legend small">
              {Object.entries(s.wakes).map(([k, n]) => (
                <li key={k}>
                  {WAKE[k] ?? k}: {n} {s.curatorByWake[k] ? <span className="muted">· {formatTokens(totalTok(s.curatorByWake[k]))}</span> : null}
                </li>
              ))}
            </ul>
          )}

          {s.slowest.length > 0 && (
            <>
              <h3 className="mx-h">{t('stats.metrics.slowest')}</h3>
              <ol className="mx-slow small">
                {s.slowest.map((x) => (
                  <li key={`${x.task}:${x.phase}`}>
                    <span className="mx-slow-title">
                      {x.number ? `#${x.number} ` : ''}
                      {x.title || x.task}
                    </span>
                    <span className="muted">{PHASE[x.phase] ?? x.phase}</span> <b>{formatDuration(x.ms)}</b>
                  </li>
                ))}
              </ol>
            </>
          )}
        </>
      )}
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          {t('common.close')}
        </button>
      </div>
    </dialog>
  );
}

/** Метрики одной задачи: токены и цена по фазам и моделям, время по этапам, возвраты. */
export function TaskStatsDialog({ projectId, task, onClose }: { projectId: string; task: AgtxTask; onClose: () => void }) {
  const dialog = useModal();
  const res = useApi<TaskStats>(`/api/p/${projectId}/board/tasks/${task.id}/metrics`);
  const s = res.data;
  const returns = s ? s.returns.selfReview + s.returns.check + s.returns.review + s.returns.merge : 0;
  return (
    <dialog
      ref={dialog}
      className="dialog mx-dialog"
      onClose={onClose}
    >
      <h2>{t('stats.metrics.taskTitle', { title: task.title })}</h2>
      {res.error && <div className="banner error">{res.error}</div>}
      {s && s.tokens.turns === 0 && Object.keys(s.phaseMs).length === 0 ? (
        <p className="muted">{t('stats.metrics.noTaskData')}</p>
      ) : (
        s && (
          <>
            <p className="small">
              <b>{formatTokens(totalTok(s.tokens))}</b> {t('stats.metrics.tokensTurns', { cost: cost(s.tokens), turns: s.tokens.turns })}
              {s.outcome && ` · ${OUTCOME[s.outcome] ?? s.outcome}`}
              {(s.linesAdded > 0 || s.linesDeleted > 0) && (
                <>
                  {' · '}
                  <span className="mx-add">+{s.linesAdded}</span> <span className="mx-del">−{s.linesDeleted}</span>
                </>
              )}
            </p>

            <CacheLine
              tok={s.tokens}
              warnings={(s.sessions ?? []).filter((x) => x.low).length}
            />

            {s.byPhaseModel.length > 0 && (
              <div className="mx-scroll">
                <table className="mx-table small">
                  <thead>
                    <tr>
                      <th>{t('stats.metrics.col.stage')}</th>
                      <th>{t('stats.metrics.col.model')}</th>
                      <th>{t('stats.metrics.col.turns')}</th>
                      <th title={t('stats.metrics.col.tokensTip')}>{t('stats.metrics.col.tokens')}</th>
                      <th>{t('stats.metrics.col.price')}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {s.byPhaseModel.map((p) => (
                      <tr key={`${p.phase}:${p.model}`}>
                        <td>{PHASE[p.phase] ?? p.phase}</td>
                        <td className="mx-model">{p.model}</td>
                        <td>{p.turns}</td>
                        <td title={t('stats.usage.tokenTitle', { input: p.input, read: p.cacheRead, write: p.cacheWrite, output: p.output })}>{formatTokens(totalTok(p))}</td>
                        <td>{cost(p)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}

            {Object.keys(s.phaseMs).length > 0 && (
              <>
                <h3 className="mx-h">{t('stats.metrics.timeByStage')}</h3>
                <ul className="mx-legend small">
                  {['planning', 'running', 'review']
                    .filter((p) => s.phaseMs[p] !== undefined)
                    .map((p) => (
                      <li key={p}>
                        {PHASE[p]} <b>{formatDuration(s.phaseMs[p])}</b>
                      </li>
                    ))}
                </ul>
                <TimeBar time={s.time} />
              </>
            )}

            <h3 className="mx-h">{t('stats.metrics.returnsFailures')}</h3>
            <ul className="mx-legend small">
              <li>
                {t('stats.metrics.returns')} <b>{returns}</b>
                {returns > 0 && (
                  <span className="muted">
                    {' '}
                    ({t('stats.metrics.returnsDetail', { self: s.returns.selfReview, check: s.returns.check, review: s.returns.review, merge: s.returns.merge })})
                  </span>
                )}
              </li>
              <li>
                {t('stats.metrics.restarts')} <b>{s.restarts}</b>, {t('stats.metrics.recoveries')} <b>{s.recoveries}</b>
              </li>
              <li>
                {t('stats.metrics.switches')} <b>{s.modelSwitches}</b>, {t('stats.metrics.toFallback')} <b>{s.failovers}</b>
              </li>
            </ul>
          </>
        )
      )}
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          {t('common.close')}
        </button>
      </div>
    </dialog>
  );
}
