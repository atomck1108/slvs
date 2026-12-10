import { useState } from 'react';
import { api, errorText, useApi, useDeskEvents } from '../api.ts';
import { useDesk } from '../desk.ts';
import {
  indicator,
  problemAction,
  problemDetail,
  problemLink,
  problemTitle,
  PROBLEMS_TEXT as T,
  type ProblemAction,
  type ProblemItem,
  type ProblemsResponse,
} from '../problemsText.ts';
import { useVisibleInterval } from '../useVisibleInterval.ts';
import { Icon } from './Icon.tsx';
import { ReportProblemDialog } from './ReportProblem.tsx';
import { usePopover } from './TopbarStatus.tsx';

/** События, после которых список мог измениться (остальное — опрос). */
const REFRESH_ON = new Set(['disk-changed', 'update-changed', 'claude-stop', 'model-failover', 'models-changed', 'provider-health']);

function ActionButton({ action, primary, onDone }: { action: ProblemAction; primary: boolean; onDone: () => void }) {
  const { notify } = useDesk();
  const [busy, setBusy] = useState(false);
  const cls = `btn small${primary ? ' primary' : ''}`;
  if ('href' in action) {
    return (
      <a
        className={cls}
        href={action.href}
      >
        {action.label}
      </a>
    );
  }
  const run = async () => {
    setBusy(true);
    try {
      const r = await api<unknown>(action.post, { json: action.json ?? {} });
      const msg = r && typeof r === 'object' && 'message' in r && typeof r.message === 'string' ? r.message : T.actionDone;
      notify(msg, 'ok');
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
      onDone();
    }
  };
  return (
    <button
      type="button"
      className={cls}
      disabled={busy}
      onClick={() => void run()}
    >
      {action.label}
    </button>
  );
}

function ProblemRow({ item, onDone }: { item: ProblemItem; onDone: () => void }) {
  const action = problemAction(item);
  const link = problemLink(item);
  const detail = problemDetail(item);
  return (
    <li className={`problem problem-${item.level}`}>
      <div className="problem-title">
        <Icon
          name={item.level === 'info' ? 'download' : 'alert'}
          size={14}
        />
        <span>{problemTitle(item)}</span>
      </div>
      {detail && <div className="problem-detail muted small">{detail}</div>}
      {(action || link) && (
        <div className="problem-actions">
          {action && (
            <ActionButton
              action={action}
              primary={item.level !== 'info'}
              onDone={onDone}
            />
          )}
          {link && (
            <ActionButton
              action={link}
              primary={false}
              onDone={onDone}
            />
          )}
        </div>
      )}
    </li>
  );
}

/**
 * Индикатор в шапке: что в окружении сломалось и как починить (`GET /api/problems`). Без проблем не
 * виден; число — ошибки и предупреждения (новая версия — сведение, без числа). Обновляется по событиям
 * сервера и раз в 30 с, пока вкладка видна.
 */
export function ProblemsCenter() {
  const [tick, setTick] = useState(0);
  const refresh = () => setTick((t) => t + 1);
  useDeskEvents((e) => {
    if (REFRESH_ON.has(e.type)) refresh();
  });
  useVisibleInterval(refresh, 30000);
  const items = useApi<ProblemsResponse>('/api/problems', tick).data?.items;
  const { open, setOpen, box } = usePopover();
  const [report, setReport] = useState(false);
  const ind = indicator(items);
  // Действие запущено — свежий список через пару секунд (установка, перезапуск прокси).
  const afterAction = () => {
    refresh();
    setTimeout(refresh, 3000);
  };
  return (
    <>
      {ind && items && (
        <div
          className="tb-pop"
          ref={box}
        >
          <button
            type="button"
            className={`busy-chip problems-chip ${ind.level}`}
            title={T.chipTitle(ind.count)}
            aria-label={T.chipTitle(ind.count)}
            aria-haspopup="dialog"
            aria-expanded={open}
            onClick={() => setOpen(!open)}
          >
            <Icon name={ind.level === 'info' ? 'download' : 'alert'} />
            {ind.count > 0 && <span>{ind.count}</span>}
          </button>
          {open && (
            <div
              className="tb-pop-menu problems-menu"
              role="dialog"
              aria-label={T.title}
            >
              <div className="problems-head">{T.title}</div>
              <ul className="problems-list">
                {items.map((it) => (
                  <ProblemRow
                    key={it.id}
                    item={it}
                    onDone={afterAction}
                  />
                ))}
              </ul>
              <div className="problems-foot">
                <button
                  type="button"
                  className="btn small ghost"
                  onClick={() => {
                    setOpen(false);
                    setReport(true);
                  }}
                >
                  {T.report}
                </button>
              </div>
            </div>
          )}
        </div>
      )}
      {report && <ReportProblemDialog onClose={() => setReport(false)} />}
    </>
  );
}
