import { useEffect, useState } from 'react';
import type { AgtxTask, QualityRun, TaskQuality } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useDesk } from '../desk.ts';
import { relativeTime } from '../format.ts';
import { t as tr, tMap } from '../i18n/index.ts';

/**
 * Ворота качества задачи своей доски (`board/quality/`): критерии готовности («готово, когда…»),
 * последний прогон перед слиянием — синхронизация с базой, проверки проекта, независимое ревью.
 */

const STATUS_TEXT: Record<string, string> = tMap({ ok: 'board.quality.status.ok', fail: 'board.quality.status.fail', conflict: 'board.quality.status.conflict', running: 'board.quality.status.running' });

/** Строка карточки: критерии и итог ворот (если были). */
export function QualityLine({ t }: { t: AgtxTask }) {
  const q = t.quality;
  const bad = q && (q.status === 'fail' || q.status === 'conflict');
  if (!t.acceptance && !q && !t.retryModel) return null;
  // «готово, когда …» в самих критериях — без повтора подписи.
  const accept = (t.acceptance ?? '').replace(/^(готово,?\s*когда|done\s+when)\s*[:…]*\s*/i, ''); // i18n-ok: strips the caption typed by the owner
  return (
    <div className="quality-line small">
      {t.acceptance && (
        <p
          className="quality-accept"
          title={tr('board.quality.doneWhenTitle', { text: t.acceptance })}
        >
          <span className="muted">{tr('board.quality.doneWhenLabel')} </span>
          {accept}
        </p>
      )}
      {q && q.status !== 'ok' && (
        <span
          className={`chip tiny ${bad ? 'warn' : 'muted'}`}
          title={q.reasons.join('\n') || undefined}
        >
          {tr('board.quality.gate', { status: STATUS_TEXT[q.status] ?? q.status })}
          {t.returns ? ` · ${tr('board.quality.return', { n: t.returns })}` : ''}
        </span>
      )}
      {t.retryModel && <span className="chip tiny muted">{tr('board.quality.restarted', { model: t.retryModel })}</span>}
    </div>
  );
}

function RunView({ run }: { run: QualityRun }) {
  return (
    <div className="quality-run">
      <p className="small muted">
        {tr('board.quality.run', { when: relativeTime(run.at) })} · {STATUS_TEXT[run.status] ?? run.status}
      </p>
      {run.presync && <p className="small">{tr('board.quality.presync', { text: run.presync })}</p>}
      {run.checks.length > 0 && (
        <ul className="quality-checks">
          {run.checks.map((c, i) => (
            <li key={i}>
              <span className={`chip tiny ${c.skipped ? 'muted' : c.ok ? 'ok' : 'warn'}`}>{c.skipped ? tr('board.quality.skipped') : c.ok ? 'ok' : c.timedOut ? tr('board.quality.timeout') : tr('board.quality.exitCode', { code: c.exit ?? '—' })}</span>{' '}
              <strong>{c.name}</strong> <code className="small">{c.command}</code>
              {!c.skipped && <span className="muted small"> · {tr('common.dur.s', { s: c.secs })}</span>}
              {!c.skipped && c.tail && (
                <details>
                  <summary className="small muted">{tr('board.quality.output')}</summary>
                  <pre className="quality-tail">{c.tail}</pre>
                </details>
              )}
            </li>
          ))}
        </ul>
      )}
      {run.review && (
        <div className="small">
          {tr('board.quality.review')}{run.review.model ? ` (${run.review.model})` : ''}:{' '}
          {run.review.note ? <span className="muted">{tr('board.quality.reviewSkipped', { note: run.review.note })}</span> : run.review.ok ? `ok, ${run.review.severity}` : `${tr('board.quality.rejected')}, ${run.review.severity}`}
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
          <summary className="small muted">{tr('board.quality.returnReasons', { n: run.reasons.length })}</summary>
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
      <h2 className="card-title">{tr('board.quality.doneWhenTitleCard')}</h2>
      {edit === null ? (
        <>
          {data.acceptance ? <p className="quality-accept-full">{data.acceptance}</p> : <p className="muted small">{tr('board.quality.noCriteria')}</p>}
          <button
            className="btn small"
            onClick={() => setEdit(data.acceptance)}
          >
            {data.acceptance ? tr('common.edit') : tr('board.quality.setCriteria')}
          </button>
        </>
      ) : (
        <>
          <textarea
            className="quality-accept-edit"
            rows={4}
            value={edit}
            placeholder={tr('board.dialog.acceptancePlaceholder')}
            onChange={(e) => setEdit(e.target.value)}
          />
          <div className="row-actions">
            <button
              className="btn small primary"
              disabled={busy}
              onClick={() => void save()}
            >
              {tr('common.save')}
            </button>
            <button
              className="btn small ghost"
              disabled={busy}
              onClick={() => setEdit(null)}
            >
              {tr('common.cancel')}
            </button>
          </div>
        </>
      )}
      {(data.quality || data.returns > 0 || data.retryModel) && (
        <>
          <h3 className="quality-sub">{tr('board.quality.preMerge')}</h3>
          {data.returns > 0 && (
            <p className="small">
              {tr('board.quality.returnsInRow', { n: data.returns })}
              {data.retryModel ? ` · ${tr('board.quality.restarted', { model: data.retryModel })}` : ''}
            </p>
          )}
          {data.quality && <RunView run={data.quality} />}
        </>
      )}
    </section>
  );
}
