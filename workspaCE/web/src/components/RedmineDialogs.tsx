import { useEffect, useRef, useState } from 'react';
import { api, errorText } from '../api.ts';
import { useDesk } from '../desk.ts';
import { ext } from '../ext.ts';
import { Icon } from './Icon.tsx';

/**
 * «Сменить статус» и «Создать задачу» в Redmine (`desk-rs/.../redmine_actions.rs`). Пишет в Redmine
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
  action:
    | { kind: 'status'; issue: number; statusId: number | null; priorityId?: number | null; from: string; to: string; notes: string | null }
    | {
        kind: 'create';
        project: string;
        tracker?: string | null;
        issue: { projectId: number; subject: string; description: string; trackerId: number | null; priorityId: number | null; parentIssueId: number | null };
      };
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
  const [notes, setNotes] = useState(pre?.notes ?? '');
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
        json: { statusId: status, priorityId: priorityChange, notes, draft: draft?.id ?? null },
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
        <h2>Статус и приоритет · #{issue}</h2>
        {draft && <p className="muted small">Подготовил {draft.by}: {draft.text}</p>}
        <p className="small">
          Сейчас: <strong>{data?.current.name ?? '…'}</strong>
          {data?.priority && (
            <>
              {' · приоритет '}
              <strong>{data.priority.name}</strong>
            </>
          )}
        </p>
        <label className="field">
          <span>Статус</span>
          <select
            value={status ?? ''}
            onChange={(e) => setStatus(e.target.value ? Number(e.target.value) : null)}
            disabled={!data}
          >
            <option value="">не менять ({data?.current.name ?? '…'})</option>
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
        {data?.source === 'all' && <p className="muted small">Redmine не сообщает разрешённые переходы: показаны все статусы, недопустимый Redmine отклонит.</p>}
        <label className="field">
          <span>Приоритет</span>
          <select
            value={priority ?? data?.priority?.id ?? ''}
            onChange={(e) => setPriority(e.target.value ? Number(e.target.value) : null)}
            disabled={!data || !data.priorities?.length}
          >
            {!data?.priority && <option value="">не менять</option>}
            {(data?.priorities ?? []).map((p) => (
              <option
                key={p.id}
                value={p.id}
              >
                {p.name}
                {p.id === data?.priority?.id ? ' (сейчас)' : ''}
              </option>
            ))}
          </select>
        </label>
        {data?.prioritiesError && <p className="muted small">Список приоритетов не прочитался: {data.prioritiesError}</p>}
        {data && data.statuses.length === 0 && <p className="muted small">Из этого статуса переходов нет.</p>}
        <label className="field">
          <span>Комментарий (по желанию)</span>
          <textarea
            value={notes}
            onChange={(e) => setNotes(e.target.value)}
            rows={3}
          />
        </label>
        {error && <div className="banner error">{error}</div>}
        <div className="dialog-actions">
          <button
            type="button"
            className="btn ghost"
            onClick={() => ref.current?.close()}
          >
            Отмена
          </button>
          <button
            type="submit"
            className="btn primary"
            disabled={busy || !canSave}
          >
            {busy ? 'Меняю…' : 'Сохранить'}
          </button>
        </div>
      </form>
    </dialog>
  );
}

/** «Создать задачу»: тема и описание правятся, остальное (проект, трекер, приоритет, родитель) — как подготовил куратор или чат. */
export function RedmineCreateDialog({ draft, onClose, onDone }: { draft: RedmineDraft; onClose: () => void; onDone?: () => void }) {
  const { notify } = useDesk();
  const { ref } = useModal(onClose);
  const pre = draft.action.kind === 'create' ? draft.action : null;
  const [subject, setSubject] = useState(pre?.issue.subject ?? '');
  const [description, setDescription] = useState(pre?.issue.description ?? '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!pre) return null;
  const save = async () => {
    if (!subject.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const r = await api<{ text: string }>(`/api/p/${draft.projectId}/redmine/issues`, { json: { ...pre.issue, subject, description, draft: draft.id } });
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
        <h2>Создать задачу в Redmine</h2>
        <p className="muted small">Подготовил {draft.by}: {draft.text}</p>
        <label className="field">
          <span>Тема</span>
          <input
            value={subject}
            onChange={(e) => setSubject(e.target.value)}
            maxLength={255}
          />
        </label>
        <label className="field">
          <span>Описание</span>
          <textarea
            value={description}
            onChange={(e) => setDescription(e.target.value)}
            rows={8}
          />
        </label>
        {error && <div className="banner error">{error}</div>}
        <div className="dialog-actions">
          <button
            type="button"
            className="btn ghost"
            onClick={() => ref.current?.close()}
          >
            Отмена
          </button>
          <button
            type="submit"
            className="btn primary"
            disabled={busy || !subject.trim()}
          >
            {busy ? 'Создаю…' : 'Создать'}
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
  if (draft.action.kind === 'create') return <RedmineCreateDialog draft={draft} onClose={onClose} onDone={onDone} />;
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
        title="Статус задачи в Redmine"
      >
        <Icon name="refresh" /> Статус и приоритет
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
