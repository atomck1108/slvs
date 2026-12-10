import type { AgtxTask, TaskSchedule } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { t as tr, tMap } from '../i18n/index.ts';

/**
 * Планирование задачи своей доски (`board/schedule.rs`): оценка размера, ожидание в очереди
 * («ждёт #N: пересекаются файлы …», «план готов, ждёт слота»), предпланирование и пропуск Planning.
 */

const SIZE_HINT: Record<string, string> = tMap({ S: 'board.schedule.size.S', M: 'board.schedule.size.M', L: 'board.schedule.size.L' });

/** Строка карточки: причина ожидания и отметки планирования. */
export function SchedLine({ t }: { t: AgtxTask }) {
  if (!t.waitReason && !t.prePlan && !t.skippedPlanning && !t.sizeEst) return null;
  return (
    <div className="sched-line small">
      {t.waitReason && (
        <p
          className="sched-wait"
          title={t.touches?.length ? tr('board.schedule.files', { list: t.touches.join(', ') }) : undefined}
        >
          {t.waitReason}
        </p>
      )}
      <div className="sched-chips">
        {t.sizeEst && !t.size && (
          <span
            className="chip tiny muted"
            title={tr('board.schedule.sizeTitle', { size: SIZE_HINT[t.sizeEst] ?? t.sizeEst })}
          >
            {t.sizeEst}?
          </span>
        )}
        {t.prePlan && (
          <span
            className="chip tiny"
            title={tr('board.schedule.prePlanTitle')}
          >
            {tr('board.schedule.prePlan')}
          </span>
        )}
        {t.skippedPlanning && (
          <span
            className="chip tiny muted"
            title={tr('board.schedule.skipTitle')}
          >
            {tr('board.schedule.skip')}
          </span>
        )}
      </div>
    </div>
  );
}

/** Карточка на странице задачи: ожидание в очереди, файлы задачи (размер правится в карточке бюджета). */
export function TaskScheduleCard({ projectId, taskId, tick }: { projectId: string; taskId: string; tick: number }) {
  const { data } = useApi<TaskSchedule>(`/api/p/${projectId}/board/tasks/${encodeURIComponent(taskId)}/schedule`, tick);
  if (!data) return null;
  const files = [...new Set([...(data.touched ?? []), ...(data.touches ?? [])])];
  return (
    <section className="card sched-card">
      <div className="card-title">{tr('board.schedule.queue')}</div>
      {data.waitReason && <p className="sched-wait small">{data.waitReason}</p>}
      {data.prePlan && <p className="small muted">{tr('board.schedule.prePlanText')}</p>}
      <div className="settings-inline">
        {data.size ? (
          <span className="small">{tr('board.schedule.sizeLine', { size: data.size })}</span>
        ) : data.sizeEst ? (
          <span className="small muted">{tr('board.schedule.sizeEst', { size: data.sizeEst })}</span>
        ) : null}
        {data.skippedPlanning && <span className="chip tiny muted">{tr('board.schedule.skip')}</span>}
      </div>
      {files.length > 0 ? (
        <p className="small sched-files">
          <span className="muted">{tr('board.schedule.filesLabel')} </span>
          {files.slice(0, 20).join(', ')}
          {files.length > 20 ? ` ${tr('board.schedule.andMore', { n: files.length - 20 })}` : ''}
        </p>
      ) : (
        <p className="small muted">{tr('board.schedule.filesUnknown')}</p>
      )}
    </section>
  );
}
