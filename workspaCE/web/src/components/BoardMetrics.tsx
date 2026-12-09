import { useEffect, useRef, useState } from 'react';
import type { AgtxTask } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { useBothub } from '../desk.ts';
import { formatCost, formatDuration, formatTokens } from '../format.ts';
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

export const totalTok = (t: Tok): number => t.input + t.output + t.cacheRead + t.cacheWrite;

/** Доля входа из кэша промптов: cache_read / (input + cache_read + cache_write). */
export function cacheRatio(t: Tok): number | null {
  const all = t.input + t.cacheRead + t.cacheWrite;
  return all > 0 ? t.cacheRead / all : null;
}

const pct = (x: number | null): string => (x === null ? '—' : `${Math.round(x * 100)}%`);

function CacheLine({ t, warnings }: { t: Tok; warnings: number }) {
  const r = cacheRatio(t);
  if (r === null) return null;
  return (
    <p className="small">
      Кэш промптов: <b>{pct(r)}</b> входа из кэша
      {warnings > 0 && <span className="muted"> · кэш промптов почти не работает в {warnings} сесс. — что-то меняет начало промпта</span>}
    </p>
  );
}

const PHASE: Record<string, string> = { planning: 'Planning', running: 'Running', review: 'Review', restart: 'перезапуск', recover: 'подъём', curator: 'куратор', gate: 'ревьюер ворот' };
const WAKE: Record<string, string> = { auto: 'по плану', event: 'событием доски', owner: 'владельцем', other: 'до отметки' };
const OUTCOME: Record<string, string> = { done: 'готова', cancelled: 'остановлена', failed: 'встала' };

/** Части времени: подпись и цвет полосы. */
export const TIME_PARTS: { key: keyof Times; label: string; cls: string }[] = [
  { key: 'work', label: 'работа', cls: 'work' },
  { key: 'permitCurator', label: 'разрешение у куратора', cls: 'curator' },
  { key: 'owner', label: 'ждёт владельца', cls: 'owner' },
  { key: 'curator', label: 'ответ куратора', cls: 'ask' },
  { key: 'failover', label: 'смена модели, лимиты', cls: 'failover' },
  { key: 'queue', label: 'очередь', cls: 'queue' },
];

function cost(t: Tok): string {
  if (t.turns > 0 && t.unpriced === t.turns) return '—';
  const how = t.cost <= 0 ? '' : (t.exact ?? 0) >= t.cost - 1e-9 ? ' точно' : (t.exact ?? 0) > 0 ? ' (часть точно)' : ' оценка';
  return `${formatCost(t.cost)}${t.unpriced > 0 ? '+' : ''}${how}`;
}

function dur(ms: number): string {
  return ms > 0 ? formatDuration(ms) : '—';
}

function TimeBar({ time }: { time: Times }) {
  const total = TIME_PARTS.reduce((s, p) => s + time[p.key], 0);
  if (total <= 0) return <p className="muted small">Времени по фазам пока нет.</p>;
  return (
    <>
      <div
        className="mx-bar"
        role="img"
        aria-label="Время по видам"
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
      <h2>Статистика доски</h2>
      <a
        className="small"
        href="#/p/_spend/settings"
        onClick={onClose}
      >
        Траты всех проектов в $ и экономия кэша →
      </a>
      {res.error && <div className="banner error">{res.error}</div>}
      {s && !s.hasData && <p className="muted">Данных пока нет: они копятся с ходами агентов и куратора.</p>}
      {s && s.hasData && (
        <>
          <div className="mx-tiles">
            {s.windows.map((w) => (
              <button
                key={w.days}
                className={`mx-tile${w.days === days ? ' on' : ''}`}
                onClick={() => setDays(w.days)}
                title="Подробности за этот срок"
              >
                <span className="muted small">{w.days === 1 ? '24 ч' : `${w.days} д`}</span>
                <b>{formatTokens(totalTok(w.tokens))}</b>
                <span className="small">{cost(w.tokens)}</span>
                <span className="muted small">
                  задач {w.tasks} · готово {w.done}
                  {w.returns > 0 ? ` · возвратов ${w.returns}` : ''}
                </span>
              </button>
            ))}
          </div>

          <h3 className="mx-h">По моделям</h3>
          {s.models.length === 0 ? (
            <p className="muted small">Ходов агентов за срок нет.</p>
          ) : (
            <div className="mx-scroll">
              <table className="mx-table small">
                <thead>
                  <tr>
                    <th>Модель</th>
                    <th>Задач</th>
                    <th title="Готовы из законченных">Успех</th>
                    <th>Токенов</th>
                    <th>Цена</th>
                    <th title="Время ходов на задачу">Время</th>
                    <th title="Возвратов на доработку">Возвр.</th>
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
              <p className="muted small">Средние на задачу; цена — по «Ценам моделей»{bothub ? ' (настоящая стоимость BotHub — точно)' : ''}, без цены — «—».</p>
            </div>
          )}

          <CacheLine
            t={s.tokens}
            warnings={s.cacheWarnings?.length ?? 0}
          />
          {(s.cacheWarnings ?? []).length > 0 && (
            <ul className="mx-legend small muted">
              {(s.cacheWarnings ?? []).map((w) => (
                <li key={w.session}>
                  {w.task ? `#${w.number} ${w.title}` : 'куратор'}: {pct(w.ratio)} за последние ходы ({w.turns} ходов)
                </li>
              ))}
            </ul>
          )}
          {s.usdRub ? <p className="muted small">Курс: {s.usdRub} ₽ за $ · за срок ≈ {Math.round(s.tokens.cost * s.usdRub).toLocaleString('ru')} ₽</p> : null}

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

          <h3 className="mx-h">Время задач</h3>
          <TimeBar time={s.time} />

          <h3 className="mx-h">Куратор</h3>
          <p className="small">
            {formatTokens(totalTok(s.curator))} токенов, {cost(s.curator)} — <b>{Math.round(s.curatorShare * 100)}%</b> всех токенов доски · ходов {s.curator.turns}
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
              <h3 className="mx-h">Самые долгие этапы</h3>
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
          Закрыть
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
      <h2>Статистика: {task.title}</h2>
      {res.error && <div className="banner error">{res.error}</div>}
      {s && s.tokens.turns === 0 && Object.keys(s.phaseMs).length === 0 ? (
        <p className="muted">По задаче ещё нет данных.</p>
      ) : (
        s && (
          <>
            <p className="small">
              <b>{formatTokens(totalTok(s.tokens))}</b> токенов · {cost(s.tokens)} · ходов {s.tokens.turns}
              {s.outcome && ` · ${OUTCOME[s.outcome] ?? s.outcome}`}
              {(s.linesAdded > 0 || s.linesDeleted > 0) && (
                <>
                  {' · '}
                  <span className="mx-add">+{s.linesAdded}</span> <span className="mx-del">−{s.linesDeleted}</span>
                </>
              )}
            </p>

            <CacheLine
              t={s.tokens}
              warnings={(s.sessions ?? []).filter((x) => x.low).length}
            />

            {s.byPhaseModel.length > 0 && (
              <div className="mx-scroll">
                <table className="mx-table small">
                  <thead>
                    <tr>
                      <th>Этап</th>
                      <th>Модель</th>
                      <th>Ходов</th>
                      <th title="вход / выход / кэш">Токенов</th>
                      <th>Цена</th>
                    </tr>
                  </thead>
                  <tbody>
                    {s.byPhaseModel.map((p) => (
                      <tr key={`${p.phase}:${p.model}`}>
                        <td>{PHASE[p.phase] ?? p.phase}</td>
                        <td className="mx-model">{p.model}</td>
                        <td>{p.turns}</td>
                        <td title={`вход ${p.input}, выход ${p.output}, кэш: чтение ${p.cacheRead}, запись ${p.cacheWrite}`}>{formatTokens(totalTok(p))}</td>
                        <td>{cost(p)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}

            {Object.keys(s.phaseMs).length > 0 && (
              <>
                <h3 className="mx-h">Время по этапам</h3>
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

            <h3 className="mx-h">Возвраты и сбои</h3>
            <ul className="mx-legend small">
              <li>
                возвратов <b>{returns}</b>
                {returns > 0 && (
                  <span className="muted">
                    {' '}
                    (ревью агента {s.returns.selfReview}, проверки {s.returns.check}, независимое ревью {s.returns.review}, слияние {s.returns.merge})
                  </span>
                )}
              </li>
              <li>
                перезапусков <b>{s.restarts}</b>, подъёмов после сбоя <b>{s.recoveries}</b>
              </li>
              <li>
                смен модели <b>{s.modelSwitches}</b>, из них на запасную <b>{s.failovers}</b>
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
          Закрыть
        </button>
      </div>
    </dialog>
  );
}
