import type { AgtxTask, TaskSchedule } from '../../../shared/types.ts';
import { useApi } from '../api.ts';

/**
 * Планирование задачи своей доски (`board/schedule.rs`): оценка размера, ожидание в очереди
 * («ждёт #N: пересекаются файлы …», «план готов, ждёт слота»), предпланирование и пропуск Planning.
 */

const SIZE_HINT: Record<string, string> = { S: 'маленькая', M: 'средняя', L: 'большая' };

/** Строка карточки: причина ожидания и отметки планирования. */
export function SchedLine({ t }: { t: AgtxTask }) {
  if (!t.waitReason && !t.prePlan && !t.skippedPlanning && !t.sizeEst) return null;
  return (
    <div className="sched-line small">
      {t.waitReason && (
        <p
          className="sched-wait"
          title={t.touches?.length ? `Файлы задачи: ${t.touches.join(', ')}` : undefined}
        >
          {t.waitReason}
        </p>
      )}
      <div className="sched-chips">
        {t.sizeEst && !t.size && (
          <span
            className="chip tiny muted"
            title={`Оценка панели: ${SIZE_HINT[t.sizeEst] ?? t.sizeEst} задача (размер задают куратор, владелец или агент на Planning)`}
          >
            {t.sizeEst}?
          </span>
        )}
        {t.prePlan && (
          <span
            className="chip tiny"
            title="Планирует заранее в доп. слоте, пока места Running заняты"
          >
            предплан
          </span>
        )}
        {t.skippedPlanning && (
          <span
            className="chip tiny muted"
            title="Маленькая задача: без фазы Planning, план на ходу"
          >
            без Planning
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
      <div className="card-title">Очередь</div>
      {data.waitReason && <p className="sched-wait small">{data.waitReason}</p>}
      {data.prePlan && <p className="small muted">Планирует заранее в доп. слоте, пока места Running заняты.</p>}
      <div className="settings-inline">
        {data.size ? (
          <span className="small">Размер {data.size}</span>
        ) : data.sizeEst ? (
          <span className="small muted">Размер по оценке панели: {data.sizeEst}</span>
        ) : null}
        {data.skippedPlanning && <span className="chip tiny muted">без Planning</span>}
      </div>
      {files.length > 0 ? (
        <p className="small sched-files">
          <span className="muted">Файлы задачи: </span>
          {files.slice(0, 20).join(', ')}
          {files.length > 20 ? ` и ещё ${files.length - 20}` : ''}
        </p>
      ) : (
        <p className="small muted">Файлы задачи ещё не известны — агент перечислит их в плане (touches).</p>
      )}
    </section>
  );
}
