import { useCallback, useEffect, useRef, useState } from 'react';
import type { Approval, ApprovalBy, ApprovalDecideReply, ApprovalState } from '../../../shared/types.ts';
import { api, errorText, useDeskEvents } from '../api.ts';
import { DigestQuestions } from './DecisionsDigest.tsx';
import { RedmineDraftDialog } from './RedmineDialogs.tsx';
import { Icon } from './Icon.tsx';

const BY_LABEL: Record<ApprovalBy, string> = { pc: 'на ПК', phone: 'на телефоне', ui: 'в панели', chat: 'в чате' };
const STATE_LABEL: Record<ApprovalState, string> = {
  pending: 'ждёт',
  allowed: 'разрешено',
  denied: 'отклонено',
  answered: 'отвечено',
  expired: 'больше не ждёт',
};

/** «уже решено (на телефоне): разрешено» — для опоздавшего нажатия. */
export function alreadyText(state: ApprovalState, by: ApprovalBy | null): string {
  if (state === 'expired') return 'уже не ждёт (сессия закрыта или запрос отозван)';
  return `уже решено${by ? ` (${BY_LABEL[by]})` : ''}: ${STATE_LABEL[state]}`;
}

function ago(iso: string): string {
  const s = Math.max(0, Math.round((Date.now() - Date.parse(iso)) / 1000));
  if (s < 60) return 'только что';
  if (s < 3600) return `${Math.floor(s / 60)} мин назад`;
  return `${Math.floor(s / 3600)} ч назад`;
}

interface Row {
  approval: Approval;
  busy: boolean;
  /** Действие не удалось (Redmine отказал): карточка ждёт, причина — под кнопками. */
  error?: string | null;
  /** Итог нажатия: строка остаётся на пару секунд с этим текстом. */
  note: string | null;
}

/** Все запросы разрешения из всех проектов и сессий, обновляются по событиям сервера. */
export function useApprovals() {
  const [rows, setRows] = useState<Row[]>([]);
  const [error, setError] = useState<string | null>(null);
  const timers = useRef(new Map<string, ReturnType<typeof setTimeout>>());

  const load = useCallback(async () => {
    try {
      const data = await api<{ approvals: Approval[] }>('/api/approvals');
      setError(null);
      setRows((old) => data.approvals.map((a) => old.find((r) => r.approval.id === a.id) ?? { approval: a, busy: false, note: null }));
    } catch (e) {
      // TS-сервер этого не умеет — тогда индикатора просто нет.
      setError(errorText(e));
    }
  }, []);

  useEffect(() => {
    void load();
    const t = timers.current;
    return () => t.forEach(clearTimeout);
  }, [load]);

  const dropLater = useCallback((id: string, ms = 2500) => {
    clearTimeout(timers.current.get(id));
    timers.current.set(
      id,
      setTimeout(() => setRows((list) => list.filter((r) => r.approval.id !== id)), ms),
    );
  }, []);

  useDeskEvents((event) => {
    if (event.type === 'approval-new') {
      setRows((list) => (list.some((r) => r.approval.id === event.approval.id) ? list : [...list, { approval: event.approval, busy: false, note: null }]));
    } else if (event.type === 'approval-resolved') {
      // Решённое пропадает сразу; если его только что нажали здесь — после короткой подписи.
      setRows((list) => list.filter((r) => r.approval.id !== event.id || r.busy || r.note !== null));
    } else if (event.type === 'sessions-changed') {
      void load();
    }
  });

  const decide = useCallback(
    async (id: string, decision: 'allow' | 'deny' | 'allow_always') => {
      setRows((list) => list.map((r) => (r.approval.id === id ? { ...r, busy: true } : r)));
      let note: string;
      try {
        const reply = await api<ApprovalDecideReply>(`/api/approvals/${encodeURIComponent(id)}/decide`, { json: { decision, by: 'ui' } });
        if (reply.error) {
          setRows((list) => list.map((r) => (r.approval.id === id ? { ...r, busy: false, error: reply.error } : r)));
          return;
        }
        note = reply.already ? alreadyText(reply.state, reply.by) : STATE_LABEL[reply.state];
      } catch (e) {
        note = errorText(e);
      }
      setRows((list) => list.map((r) => (r.approval.id === id ? { ...r, busy: false, note } : r)));
      dropLater(id);
    },
    [dropLater],
  );

  return { rows, error, decide };
}

/** Кнопка «Ждут решения (N)» в верхней панели и список под ней. */
export function ApprovalsButton() {
  const { rows, error, decide } = useApprovals();
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const pending = rows.filter((r) => r.note === null).length;
  // «Изменить» у карточки Redmine (и push с `?redmineDraft=<id>`): диалог с подготовленным.
  const [draft, setDraft] = useState<string | null>(null);
  useEffect(() => {
    const check = () => {
      const id = new URLSearchParams(location.hash.split('?')[1] ?? '').get('redmineDraft');
      if (id) setDraft(id);
    };
    check();
    window.addEventListener('hashchange', check);
    return () => window.removeEventListener('hashchange', check);
  }, []);
  const draftDialog = draft ? (
    <RedmineDraftDialog
      draftId={draft}
      onClose={() => {
        setDraft(null);
        if (location.hash.includes('redmineDraft=')) history.replaceState(null, '', location.hash.replace(/[?&]redmineDraft=[^&]*/, ''));
      }}
    />
  ) : null;

  // Push «Нужны решения» ведёт на `#/…?decisions=<id>`: открыть список, ответы — в карточке.
  useEffect(() => {
    const check = () => {
      if (new URLSearchParams(location.hash.split('?')[1] ?? '').get('decisions')) setOpen(true);
    };
    check();
    window.addEventListener('hashchange', check);
    return () => window.removeEventListener('hashchange', check);
  }, []);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (box.current && !box.current.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false);
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);

  if (error !== null && rows.length === 0) return draftDialog;
  if (rows.length === 0 && !open) return draftDialog;

  return (
    <div
      className="approvals"
      ref={box}
    >
      <button
        className={`approvals-chip${pending > 0 ? ' on' : ''}`}
        onClick={() => setOpen(!open)}
        title="Запросы разрешения из всех проектов и сессий"
        aria-expanded={open}
      >
        <Icon name="bell" />
        <span className="hide-sm">Ждут решения</span>
        <span className="approvals-count">{pending}</span>
      </button>
      {open && (
        <div
          className="approvals-panel"
          role="dialog"
          aria-label="Ждут решения"
        >
          <div className="approvals-head">
            <strong>Ждут решения</strong>
            <span className="muted">{pending ? `${pending} · проектов: ${new Set(rows.map((r) => r.approval.projectId)).size}` : 'ничего не ждёт'}</span>
          </div>
          {rows.length === 0 && <div className="approvals-empty muted">Агенты ничего не ждут.</div>}
          <ul className="approvals-list">
            {rows.map(({ approval: a, busy, note, error: rowError }) => (
              <li
                key={a.id}
                className={`approval-row${note !== null ? ' done' : ''}`}
              >
                <div className="approval-top">
                  <span className="approval-project">{a.projectName}</span>
                  {a.agent && <span className="approval-agent muted">{a.agent}</span>}
                  <span className="approval-tool">{a.kind === 'question' ? 'вопрос' : a.kind === 'plan' ? 'план' : a.kind === 'rule' ? 'правило' : a.kind === 'digest' ? 'решения' : a.kind === 'budget' ? 'бюджет' : a.kind === 'report' ? 'отчёт' : a.kind === 'redmine' ? 'Redmine' : a.toolName}</span>
                  <span className="muted approval-time">{ago(a.createdAt)}</span>
                </div>
                {a.kind === 'digest' ? <strong className="approval-summary">{a.toolName}</strong> : <code className="approval-summary">{a.summary}</code>}
                <a
                  className="approval-session"
                  href={a.url}
                  onClick={() => setOpen(false)}
                >
                  {a.kind === 'rule' ? `Разрешать всегда: ${a.summary}? · ${a.sessionTitle}` : a.kind === 'digest' ? 'к доске проекта' : a.kind === 'report' ? 'Открыть отчёт' : a.sessionTitle || 'сессия'} →
                </a>
                <div className="approval-actions">
                  {note !== null ? (
                    <span className="approval-note">{note}</span>
                  ) : a.kind === 'budget' ? (
                    <>
                      <button
                        className="btn primary small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'allow')}
                      >
                        Продолжить ({a.summary.match(/\+\$[\d.]+/)?.[0] ?? '+'})
                      </button>
                      <button
                        className="btn ghost small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'deny')}
                      >
                        Остановить
                      </button>
                    </>
                  ) : a.kind === 'redmine' ? (
                    <>
                      <button
                        className="btn primary small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'allow')}
                      >
                        Подтвердить
                      </button>
                      <button
                        className="btn small"
                        disabled={busy}
                        onClick={() => setDraft(a.id)}
                      >
                        Изменить
                      </button>
                      <button
                        className="btn ghost small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'deny')}
                      >
                        Отмена
                      </button>
                    </>
                  ) : a.kind === 'report' ? (
                    <button
                      className="btn ghost small"
                      disabled={busy}
                      onClick={() => void decide(a.id, 'allow')}
                    >
                      Прочитано
                    </button>
                  ) : a.kind === 'digest' ? (
                    <DigestQuestions digest={a.id} />
                  ) : a.kind === 'rule' ? (
                    <>
                      <button
                        className="btn primary small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'allow')}
                      >
                        Разрешать всегда
                      </button>
                      <button
                        className="btn ghost small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'deny')}
                      >
                        Не предлагать
                      </button>
                    </>
                  ) : a.kind === 'tool' ? (
                    <>
                      <button
                        className="btn primary small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'allow')}
                      >
                        Разрешить
                      </button>
                      {a.canRemember && (
                        <button
                          className="btn small"
                          disabled={busy}
                          onClick={() => void decide(a.id, 'allow_always')}
                          title={a.rememberLabel?.length ? `Больше не спрашивать в этом проекте: ${a.rememberLabel.join(', ')}` : 'Больше не спрашивать про такие действия'}
                        >
                          Разрешать всегда
                        </button>
                      )}
                      <button
                        className="btn ghost small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'deny')}
                      >
                        Отклонить
                      </button>
                    </>
                  ) : (
                    <a
                      className="btn small"
                      href={a.url}
                      onClick={() => setOpen(false)}
                    >
                      Открыть и ответить
                    </a>
                  )}
                </div>
                {rowError && <div className="approval-error small">{rowError}</div>}
              </li>
            ))}
          </ul>
        </div>
      )}
      {draftDialog}
    </div>
  );
}

/** `#/…?session=<id>` (уведомления, «Ждут решения»): открыть Claude на этой сессии. */
export function useSessionFromHash(open: (sessionId: string) => void) {
  const handler = useRef(open);
  handler.current = open;
  useEffect(() => {
    const check = () => {
      const [path, query] = location.hash.split('?');
      const id = new URLSearchParams(query ?? '').get('session');
      if (!id) return;
      // Сначала убрать `?session` из адреса (запись истории та же — её глубину на телефоне не теряем),
      // потом открыть чат: на телефоне он кладёт свою запись, и «назад» на эту не откроет сессию снова.
      history.replaceState(history.state, '', `${location.pathname}${location.search}${path}`);
      handler.current(id);
    };
    check();
    window.addEventListener('hashchange', check);
    return () => window.removeEventListener('hashchange', check);
  }, []);
}
