import { useEffect, useState } from 'react';
import type { AgtxTask, QualityRun, TaskQuality } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useDesk } from '../desk.ts';
import { relativeTime } from '../format.ts';

/**
 * Ворота качества задачи своей доски (`board/quality/`): критерии готовности («готово, когда…»),
 * последний прогон перед слиянием — синхронизация с базой, проверки проекта, независимое ревью.
 */

const STATUS_TEXT: Record<string, string> = { ok: 'прошла', fail: 'не прошла', conflict: 'конфликт с базой', running: 'идут проверки' };

/** Строка карточки: критерии и итог ворот (если были). */
export function QualityLine({ t }: { t: AgtxTask }) {
  const q = t.quality;
  const bad = q && (q.status === 'fail' || q.status === 'conflict');
  if (!t.acceptance && !q && !t.retryModel) return null;
  // «готово, когда …» в самих критериях — без повтора подписи.
  const accept = (t.acceptance ?? '').replace(/^готово,?\s*когда\s*[:…]*\s*/i, '');
  return (
    <div className="quality-line small">
      {t.acceptance && (
        <p
          className="quality-accept"
          title={`Готово, когда: ${t.acceptance}`}
        >
          <span className="muted">Готово, когда: </span>
          {accept}
        </p>
      )}
      {q && q.status !== 'ok' && (
        <span
          className={`chip tiny ${bad ? 'warn' : 'muted'}`}
          title={q.reasons.join('\n') || undefined}
        >
          ворота: {STATUS_TEXT[q.status] ?? q.status}
          {t.returns ? ` · возврат ${t.returns}` : ''}
        </span>
      )}
      {t.retryModel && <span className="chip tiny muted">перезапущена на {t.retryModel}</span>}
    </div>
  );
}

function RunView({ run }: { run: QualityRun }) {
  return (
    <div className="quality-run">
      <p className="small muted">
        Прогон {relativeTime(run.at)} · {STATUS_TEXT[run.status] ?? run.status}
      </p>
      {run.presync && <p className="small">Синхронизация с базой: {run.presync}</p>}
      {run.checks.length > 0 && (
        <ul className="quality-checks">
          {run.checks.map((c, i) => (
            <li key={i}>
              <span className={`chip tiny ${c.skipped ? 'muted' : c.ok ? 'ok' : 'warn'}`}>{c.skipped ? 'пропущена' : c.ok ? 'ok' : c.timedOut ? 'таймаут' : `код ${c.exit ?? '—'}`}</span>{' '}
              <strong>{c.name}</strong> <code className="small">{c.command}</code>
              {!c.skipped && <span className="muted small"> · {c.secs} с</span>}
              {!c.skipped && c.tail && (
                <details>
                  <summary className="small muted">вывод</summary>
                  <pre className="quality-tail">{c.tail}</pre>
                </details>
              )}
            </li>
          ))}
        </ul>
      )}
      {run.review && (
        <div className="small">
          Независимое ревью{run.review.model ? ` (${run.review.model})` : ''}:{' '}
          {run.review.note ? <span className="muted">не состоялось — {run.review.note}</span> : run.review.ok ? `ok, ${run.review.severity}` : `отклонено, ${run.review.severity}`}
          {run.review.problems.length > 0 && (
            <ul>
              {run.review.problems.map((p, i) => (
                <li key={i}>{p}</li>
              ))}
            </ul>
          )}
        </div>
      )}
      {run.reasons.length > 0 && (
        <details>
          <summary className="small muted">Причины возвратов ({run.reasons.length})</summary>
          <ul className="small">
            {run.reasons.map((r, i) => (
              <li key={i}>{r}</li>
            ))}
          </ul>
        </details>
      )}
    </div>
  );
}

/** Карточка на странице задачи: критерии (правит владелец) и последний прогон ворот. */
export function TaskQualityCard({ projectId, taskId, tick }: { projectId: string; taskId: string; tick: number }) {
  const { notify } = useDesk();
  const { data, reload } = useApi<TaskQuality>(`/api/p/${projectId}/board/tasks/${encodeURIComponent(taskId)}/quality`, tick);
  const [edit, setEdit] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => setEdit(null), [taskId]);
  if (!data) return null;
  const save = async () => {
    if (edit === null) return;
    setBusy(true);
    try {
      await api(`/api/p/${projectId}/board/tasks/${encodeURIComponent(taskId)}/acceptance`, { json: { acceptance: edit } });
      setEdit(null);
      void reload();
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <h2 className="card-title">Готово, когда…</h2>
      {edit === null ? (
        <>
          {data.acceptance ? <p className="quality-accept-full">{data.acceptance}</p> : <p className="muted small">Критериев нет — агент сформулирует их в плане.</p>}
          <button
            className="btn small"
            onClick={() => setEdit(data.acceptance)}
          >
            {data.acceptance ? 'Изменить' : 'Задать критерии'}
          </button>
        </>
      ) : (
        <>
          <textarea
            className="quality-accept-edit"
            rows={4}
            value={edit}
            placeholder="кнопка сохраняет черновик; тесты зелёные"
            onChange={(e) => setEdit(e.target.value)}
          />
          <div className="row-actions">
            <button
              className="btn small primary"
              disabled={busy}
              onClick={() => void save()}
            >
              Сохранить
            </button>
            <button
              className="btn small ghost"
              disabled={busy}
              onClick={() => setEdit(null)}
            >
              Отмена
            </button>
          </div>
        </>
      )}
      {(data.quality || data.returns > 0 || data.retryModel) && (
        <>
          <h3 className="quality-sub">Проверка перед слиянием</h3>
          {data.returns > 0 && (
            <p className="small">
              Возвратов подряд: {data.returns}
              {data.retryModel ? ` · перезапущена на ${data.retryModel}` : ''}
            </p>
          )}
          {data.quality && <RunView run={data.quality} />}
        </>
      )}
    </section>
  );
}
