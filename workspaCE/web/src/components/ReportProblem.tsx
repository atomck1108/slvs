import { useEffect, useRef, useState } from 'react';
import { api, errorText } from '../api.ts';
import { useDesk } from '../desk.ts';
import { issueLink, PROBLEMS_TEXT as T, reportBody, reportTitle, type ProblemReport } from '../problemsText.ts';

/** В буфер: Clipboard API, а где его нет (старое окно) — выделение и `execCommand`. */
async function copy(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand('copy');
    ta.remove();
    return ok;
  }
}

/**
 * «Сообщить о проблеме»: отчёт с сервера (уже очищен от личных данных), правка, затем страница нового
 * issue зеркала в браузере. Длинный текст — краткий в ссылке и полный в буфер. Ничего не отправляется.
 */
export function ReportProblemDialog({ onClose }: { onClose: () => void }) {
  const { notify } = useDesk();
  const dialog = useRef<HTMLDialogElement>(null);
  const [report, setReport] = useState<ProblemReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [title, setTitle] = useState('');
  const [body, setBody] = useState('');

  useEffect(() => {
    dialog.current?.showModal();
    api<ProblemReport>('/api/problems/report')
      .then((r) => {
        setReport(r);
        setTitle(reportTitle(r));
        setBody(reportBody(r));
      })
      .catch((e: unknown) => setError(errorText(e)));
  }, []);

  const link = report ? issueLink(report.repo, title, body) : null;
  const onOpen = () => {
    if (!link?.copy) return;
    void copy(body).then((ok) => notify(ok ? (link.url ? T.copiedHint : T.copied) : T.copyFailed, ok ? 'ok' : 'error'));
  };

  return (
    <dialog
      ref={dialog}
      className="dialog report-dialog"
      onClose={onClose}
    >
      <h2>{T.reportTitle}</h2>
      <p className="muted small">{T.reportIntro}</p>
      {error && <div className="banner error">{error}</div>}
      {!report && !error && <p className="muted">{T.reportLoading}</p>}
      {report && (
        <>
          {!report.repo && <div className="banner">{T.noRepo}</div>}
          <label className="field">
            <span>{T.fieldTitle}</span>
            <input
              value={title}
              onChange={(e) => setTitle(e.target.value)}
            />
          </label>
          <label className="field">
            <span>{T.fieldBody}</span>
            <textarea
              className="report-body"
              value={body}
              rows={16}
              spellCheck={false}
              onChange={(e) => setBody(e.target.value)}
            />
          </label>
          {link?.copy && link.url && <p className="muted small">{T.copiedHint}</p>}
        </>
      )}
      <div className="dialog-actions">
        <button
          type="button"
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          {T.cancel}
        </button>
        {link?.url ? (
          <a
            className="btn primary"
            href={link.url}
            target="_blank"
            rel="noopener noreferrer"
            onClick={onOpen}
          >
            {T.openIssue}
          </a>
        ) : (
          <button
            type="button"
            className="btn primary"
            disabled={!report}
            onClick={onOpen}
          >
            {T.copyOnly}
          </button>
        )}
      </div>
    </dialog>
  );
}

/** Кнопка, открывающая [`ReportProblemDialog`]. */
export function ReportProblemButton({ className = 'btn small', onOpen }: { className?: string; onOpen?: () => void }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        type="button"
        className={className}
        onClick={() => {
          onOpen?.();
          setOpen(true);
        }}
      >
        {T.report}
      </button>
      {open && <ReportProblemDialog onClose={() => setOpen(false)} />}
    </>
  );
}
