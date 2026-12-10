import { useEffect, useRef, useState } from 'react';
import { api, errorText } from '../api.ts';
import { useDesk } from '../desk.ts';
import { ext } from '../ext.ts';
import { t } from '../i18n/index.ts';
import { Icon } from './Icon.tsx';

/**
 * «Сменить статус» (и приоритет) в Redmine (`desk-rs/.../redmine_actions.rs`). Пишет в Redmine
 * только кнопка владельца в диалоге. Куратор и чат готовят карточку «Подтвердить / Изменить / Отмена»;
 * «Изменить» открывает этот же диалог с подготовленным (`draft`), и запись закрывает карточку.
 */

interface Status {
  id: number;
  name: string;
  isClosed: boolean;
}

interface Priority {
  id: number;
  name: string;
}

/** Окно смены статуса: разрешённые статусы, текущий приоритет и список приоритетов. */
interface StatusForm {
  current: Status;
  statuses: Status[];
  source: 'allowed' | 'all';
  priority?: Priority | null;
  priorities?: Priority[];
  prioritiesError?: string | null;
}

/** Черновик карточки (`GET /api/redmine/drafts/:id`). */
export interface RedmineDraft {
  id: string;
  projectId: string;
  by: string;
  text: string;
  action: { kind: 'status'; issue: number; statusId: number | null; priorityId?: number | null; from: string; to: string };
}

function useModal(onClose: () => void) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const d = ref.current;
    if (d && !d.open) d.showModal();
  }, []);
  return { ref, onClose };
}

export function RedmineStatusDialog({
  project,
  issue,
  draft,
  onClose,
  onDone,
}: {
  project: string;
  issue: number;
  draft?: RedmineDraft | null;
  onClose: () => void;
  onDone?: () => void;
}) {
  const { notify } = useDesk();
  const { ref } = useModal(onClose);
  const pre = draft?.action.kind === 'status' ? draft.action : null;
  const [data, setData] = useState<StatusForm | null>(null);
  // null — статус не менять (можно сменить только приоритет).
  const [status, setStatus] = useState<number | null>(pre?.statusId ?? null);
  // null — приоритет не менять.
  const [priority, setPriority] = useState<number | null>(pre?.priorityId ?? null);
  // Поля сборки (ext.RedmineStatusFields) — в тело запроса.
  const [extra, setExtra] = useState<Record<string, unknown>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api<StatusForm>(`/api/p/${project}/redmine/issues/${issue}/statuses`)
      .then(setData)
      .catch((e) => setError(errorText(e)));
  }, [project, issue]);

  const priorityChange = priority != null && priority !== data?.priority?.id ? priority : null;
  const canSave = status != null || priorityChange != null;
  const save = async () => {
    if (!canSave) return;
    setBusy(true);
    setError(null);
    try {
      const r = await api<{ text: string }>(`/api/p/${project}/redmine/issues/${issue}/status`, {
        json: { ...extra, statusId: status, priorityId: priorityChange, draft: draft?.id ?? null },
      });
      notify(`Redmine: ${r.text}`, 'ok');
      onDone?.();
      ref.current?.close();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <dialog
      ref={ref}
      className="dialog redmine-dialog"
      onClose={onClose}
    >
      <form
        method="dialog"
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <h2>{t('board.rmDialog.title', { id: issue })}</h2>
        {draft && <p className="muted small">{t('board.rmDialog.preparedBy', { by: draft.by, text: draft.text })}</p>}
        <p className="small">
          {t('board.rmDialog.now')} <strong>{data?.current.name ?? '…'}</strong>
          {data?.priority && (
            <>
              {` · ${t('board.rmDialog.priorityLower')} `}
              <strong>{data.priority.name}</strong>
            </>
          )}
        </p>
        <label className="field">
          <span>{t('board.rmDialog.status')}</span>
          <select
            value={status ?? ''}
            onChange={(e) => setStatus(e.target.value ? Number(e.target.value) : null)}
            disabled={!data}
          >
            <option value="">{t('board.rmDialog.keep', { name: data?.current.name ?? '…' })}</option>
            {(data?.statuses ?? []).map((s) => (
              <option
                key={s.id}
                value={s.id}
              >
                {s.name}
              </option>
            ))}
          </select>
        </label>
        {data?.source === 'all' && <p className="muted small">{t('board.rmDialog.allStatuses')}</p>}
        <label className="field">
          <span>{t('board.rmDialog.priority')}</span>
          <select
            value={priority ?? data?.priority?.id ?? ''}
            onChange={(e) => setPriority(e.target.value ? Number(e.target.value) : null)}
            disabled={!data || !data.priorities?.length}
          >
            {!data?.priority && <option value="">{t('board.rmDialog.keepShort')}</option>}
            {(data?.priorities ?? []).map((p) => (
              <option
                key={p.id}
                value={p.id}
              >
                {p.name}
                {p.id === data?.priority?.id ? ` ${t('board.rmDialog.current')}` : ''}
              </option>
            ))}
          </select>
        </label>
        {data?.prioritiesError && <p className="muted small">{t('board.rmDialog.prioritiesFailed', { error: data.prioritiesError })}</p>}
        {data && data.statuses.length === 0 && <p className="muted small">{t('board.rmDialog.noTransitions')}</p>}
        {ext.RedmineStatusFields && (
          <ext.RedmineStatusFields
            draft={draft}
            onChange={setExtra}
          />
        )}
        {error && <div className="banner error">{error}</div>}
        <div className="dialog-actions">
          <button
            type="button"
            className="btn ghost"
            onClick={() => ref.current?.close()}
          >
            {t('common.cancel')}
          </button>
          <button
            type="submit"
            className="btn primary"
            disabled={busy || !canSave}
          >
            {busy ? t('board.rmDialog.changing') : t('common.save')}
          </button>
        </div>
      </form>
    </dialog>
  );
}

/** Диалог по черновику карточки («Изменить»): загрузить черновик и открыть нужный диалог. */
export function RedmineDraftDialog({ draftId, onClose, onDone }: { draftId: string; onClose: () => void; onDone?: () => void }) {
  const [draft, setDraft] = useState<RedmineDraft | null>(null);
  const { notify } = useDesk();
  useEffect(() => {
    api<RedmineDraft>(`/api/redmine/drafts/${encodeURIComponent(draftId)}`)
      .then(setDraft)
      .catch((e) => {
        notify(errorText(e), 'error');
        onClose();
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [draftId]);
  if (!draft) return null;
  const own = ext.redmineDraftDialog?.({ draft, onClose, onDone });
  if (own) return own;
  return (
    <RedmineStatusDialog
      project={draft.projectId}
      issue={draft.action.issue}
      draft={draft}
      onClose={onClose}
      onDone={onDone}
    />
  );
}

/** Кнопка «Сменить статус» для страниц задачи (черновики карточек открывает «Ждут решения»). */
export function RedmineActions({ project, issue, onDone }: { project: string; issue: number; onDone?: () => void }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      {ext.RedmineActions && <ext.RedmineActions project={project} issue={issue} onDone={onDone} />}
      <button
        className="btn"
        onClick={() => setOpen(true)}
        title={t('board.redmine.statusTitle')}
      >
        <Icon name="refresh" /> {t('board.rmDialog.title2')}
      </button>
      {open && (
        <RedmineStatusDialog
          project={project}
          issue={issue}
          onClose={() => setOpen(false)}
          onDone={onDone}
        />
      )}
    </>
  );
}
