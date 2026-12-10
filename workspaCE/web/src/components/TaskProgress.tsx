import { useState } from 'react';
import type { AgtxStatus } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { t, tMap } from '../i18n/index.ts';
import { useVisibleInterval } from '../useVisibleInterval.ts';
import './TaskProgress.css';

/** Пункт списка задач агента. */
export interface ProgressItem {
  text: string;
  status: 'pending' | 'in_progress' | 'completed';
}

/** Самооценка агента: строка «ПРОГРЕСС: N% — …» в его ответе. */
export interface SelfEstimate {
  percent: number;
  note: string | null;
  at: string;
  ageSecs: number;
  stale: boolean;
  lowered: boolean;
  previous: number | null;
}

/** Прогресс задачи (`desk-server/src/board/engine.rs`, `task_progress.rs`). */
export interface TaskProgressInfo {
  percent: number;
  stage: AgtxStatus;
  step: string | null;
  current: string | null;
  activity: 'thinking' | 'tool' | 'waiting' | 'blocked' | 'idle' | 'exited' | 'done' | 'unknown';
  activityLabel: string;
  idleSecs: number | null;
  updatedAt: string;
  source: 'todos' | 'plan' | 'phase' | 'git';
  approximate: boolean;
  items: ProgressItem[];
  selfEstimate: SelfEstimate | null;
}

const STAGE_TEXT: Record<AgtxStatus, string> = tMap({
  backlog: 'board.progress.stage.backlog',
  planning: 'board.progress.stage.planning',
  running: 'board.progress.stage.running',
  review: 'board.progress.stage.review',
  done: 'board.progress.stage.done',
});

/** Начало шкалы фазы — когда сервер ещё ничего не посчитал. */
const STAGE_START: Record<AgtxStatus, number> = { backlog: 0, planning: 3, running: 25, review: 90, done: 100 };

const MARK: Record<ProgressItem['status'], string> = { completed: '✓', in_progress: '●', pending: '○' };

/** Прогресс задач доски: кэш сервера, раз в 10 с и при каждом изменении доски. */
export function useBoardProgress(projectId: string, tick: number): Record<string, TaskProgressInfo> {
  const [poll, setPoll] = useState(0);
  useVisibleInterval(() => setPoll((p) => p + 1), 10_000);
  const res = useApi<{ tasks: Record<string, TaskProgressInfo> }>(`/api/p/${projectId}/board/progress`, tick + poll);
  return res.data?.tasks ?? {};
}

function ago(secs: number): string {
  if (secs < 60) return t('common.justNow');
  if (secs < 3600) return t('board.approvals.minAgo', { n: Math.round(secs / 60) });
  return t('board.approvals.hourAgo', { n: Math.round(secs / 3600) });
}

function Bar({ value, kind, title }: { value: number; kind: string; title?: string }) {
  const v = Math.max(0, Math.min(100, value));
  return (
    <div
      className="tp-bar"
      role="progressbar"
      aria-valuenow={v}
      aria-valuemin={0}
      aria-valuemax={100}
      title={title}
    >
      <div
        className={`tp-fill ${kind}`}
        style={{ transform: `translateX(${v - 100}%)` }}
      />
    </div>
  );
}

/** Две шкалы на карточке доски: «по шагам» и «оценка агента». */
export function TaskProgress({ status, progress }: { status: AgtxStatus; progress?: TaskProgressInfo }) {
  const [open, setOpen] = useState(false);
  if (status === 'backlog') return null;
  const p = progress;
  const percent = p ? p.percent : STAGE_START[status];
  const approximate = p ? p.approximate : status !== 'done';
  const est = p?.selfEstimate ?? null;
  const items = p?.items ?? [];
  const steps = p?.step ? `${p.step}${p.current ? ` · ${p.current}` : ''}` : p?.current ?? null;
  return (
    <div className="tp">
      <div className="tp-row">
        <span className="tp-label">{approximate ? t('board.progress.approx') : p?.source === 'git' ? t('board.progress.bySteps2') : t('board.progress.bySteps')}</span>
        <Bar
          value={percent}
          kind={approximate ? `approx stage-${status}` : `stage-${status}`}
          title={
            approximate
              ? t('board.progress.noSteps')
              : t('board.progress.source', { source: p?.source === 'plan' ? t('board.progress.src.plan') : p?.source === 'git' ? t('board.progress.src.git') : t('board.progress.src.todos') })
          }
        />
        <span className="tp-pct">
          {approximate ? '≈' : ''}
          {percent}%
        </span>
      </div>
      {est && (
        <div
          className={`tp-row${est.stale ? ' stale' : ''}`}
          title={est.note ?? ''}
        >
          <span className="tp-label">{t('board.progress.agentEstimate')}</span>
          <Bar
            value={est.percent}
            kind="self"
          />
          <span className="tp-pct">
            {est.lowered && (
              <span
                className="tp-down"
                title={t('board.progress.lowered', { n: est.previous ?? '?' })}
              >
                ↓
              </span>
            )}
            {est.percent}%
          </span>
        </div>
      )}
      {est && (
        <div className="tp-note">
          {est.note && <span className="tp-note-text">{est.note}</span>}
          <span className={`tp-ago${est.stale ? ' stale' : ''}`}>
            {ago(est.ageSecs)}
            {est.stale ? ` · ${t('board.progress.stale')}` : ''}
          </span>
        </div>
      )}
      {steps && <div className="tp-step">{steps}</div>}
      <div className="tp-meta">
        <span className={`chip tiny tp-stage stage-${status}`}>{STAGE_TEXT[status]}</span>
        {p && (
          <span
            className={`tp-activity act-${p.activity}`}
            title={p.activityLabel}
          >
            {/* Причину «ждёт тебя» карточка уже показывает строкой ниже. */}
            {p.activity === 'blocked' ? t('board.phase.blocked') : p.activityLabel}
          </span>
        )}
        {items.length > 0 && (
          <button
            type="button"
            className="tp-toggle"
            aria-expanded={open}
            onClick={() => setOpen((o) => !o)}
          >
            {open ? t('board.progress.hideSteps') : t('board.progress.steps', { n: items.length })}
          </button>
        )}
      </div>
      {open && items.length > 0 && (
        <ul className="tp-items">
          {items.map((it, i) => (
            <li
              key={i}
              className={`tp-item ${it.status}`}
            >
              <span className="tp-mark">{MARK[it.status]}</span>
              {it.text}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
