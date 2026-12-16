import { useCallback, useEffect, useRef, useState } from 'react';
import type { Approval, ApprovalBy, ApprovalDecideReply, ApprovalState } from '../../../shared/types.ts';
import { api, errorText, useDeskEvents } from '../api.ts';
import { t, tMap } from '../i18n/index.ts';
import { DigestQuestions } from './DecisionsDigest.tsx';
import { RedmineDraftDialog } from './RedmineDialogs.tsx';
import { SecretFileForm } from './SecretFileForm.tsx';
import { Icon } from './Icon.tsx';

const BY_LABEL: Record<ApprovalBy, string> = tMap({ pc: 'board.approvals.by.pc', phone: 'board.approvals.by.phone', ui: 'board.approvals.by.ui', chat: 'board.approvals.by.chat' });
const STATE_LABEL: Record<ApprovalState, string> = tMap({
  pending: 'board.approvals.state.pending',
  allowed: 'board.approvals.state.allowed',
  denied: 'board.approvals.state.denied',
  answered: 'board.approvals.state.answered',
  expired: 'board.approvals.state.expired',
});

/** «уже решено (на телефоне): разрешено» — для опоздавшего нажатия. */
export function alreadyText(state: ApprovalState, by: ApprovalBy | null): string {
  if (state === 'expired') return t('board.approvals.alreadyExpired');
  return t(by ? 'board.approvals.alreadyBy' : 'board.approvals.already', { by: by ? BY_LABEL[by] : '', state: STATE_LABEL[state] });
}

function ago(iso: string): string {
  const s = Math.max(0, Math.round((Date.now() - Date.parse(iso)) / 1000));
  if (s < 60) return t('common.justNow');
  if (s < 3600) return t('board.approvals.minAgo', { n: Math.floor(s / 60) });
  return t('board.approvals.hourAgo', { n: Math.floor(s / 3600) });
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

  /** Карточка решена своей формой (секретный файл): подпись на пару секунд. */
  const markDone = useCallback(
    (id: string, note: string) => {
      setRows((list) => list.map((r) => (r.approval.id === id ? { ...r, busy: false, note } : r)));
      dropLater(id);
    },
    [dropLater],
  );

  return { rows, error, decide, markDone };
}

/** Кнопка «Ждут решения (N)» в верхней панели и список под ней. */
export function ApprovalsButton() {
  const { rows, error, decide, markDone } = useApprovals();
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

  // Push «Нужны решения» ведёт на `#/…?decisions=<id>`, секретный файл — на `?secret=<id>`: открыть список.
  useEffect(() => {
    const check = () => {
      const q = new URLSearchParams(location.hash.split('?')[1] ?? '');
      if (q.get('decisions') || q.get('secret')) setOpen(true);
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
        title={t('board.approvals.chipTitle')}
        aria-expanded={open}
      >
        <Icon name="bell" />
        <span className="hide-sm">{t('board.approvals.title')}</span>
        <span className="approvals-count">{pending}</span>
      </button>
      {open && (
        <div
          className="approvals-panel"
          role="dialog"
          aria-label={t('board.approvals.title')}
        >
          <div className="approvals-head">
            <strong>{t('board.approvals.title')}</strong>
            <span className="muted">{pending ? `${pending} · ${t('board.approvals.projects', { n: new Set(rows.map((r) => r.approval.projectId)).size })}` : t('board.approvals.nothing')}</span>
          </div>
          {rows.length === 0 && <div className="approvals-empty muted">{t('board.approvals.empty')}</div>}
          <ul className="approvals-list">
            {rows.map(({ approval: a, busy, note, error: rowError }) => (
              <li
                key={a.id}
                className={`approval-row${note !== null ? ' done' : ''}`}
              >
                <div className="approval-top">
                  <span className="approval-project">{a.projectName}</span>
                  {a.agent && <span className="approval-agent muted">{a.agent}</span>}
                  <span className="approval-tool">{a.kind === 'question' ? t('board.approvals.kind.question') : a.kind === 'plan' ? t('board.approvals.kind.plan') : a.kind === 'rule' ? t('board.approvals.kind.rule') : a.kind === 'digest' ? t('board.approvals.kind.digest') : a.kind === 'budget' ? t('board.approvals.kind.budget') : a.kind === 'report' ? t('board.approvals.kind.report') : a.kind === 'redmine' ? 'Redmine' : a.kind === 'secret' ? t('board.approvals.kind.secret') : a.toolName}</span>
                  <span className="muted approval-time">{ago(a.createdAt)}</span>
                </div>
                {a.kind === 'digest' ? <strong className="approval-summary">{a.toolName}</strong> : a.kind === 'secret' ? null : <code className="approval-summary">{a.summary}</code>}
                {a.kind !== 'secret' && (
                <a
                  className="approval-session"
                  href={a.url}
                  onClick={() => setOpen(false)}
                >
                  {a.kind === 'rule' ? t('board.approvals.ruleLink', { summary: a.summary, title: a.sessionTitle }) : a.kind === 'digest' ? t('board.approvals.toBoard') : a.kind === 'report' ? t('board.approvals.openReport') : a.sessionTitle || t('board.approvals.session')} →
                </a>
                )}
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
                        {t('board.approvals.continue', { amount: a.summary.match(/\+\$[\d.]+/)?.[0] ?? '+' })}
                      </button>
                      <button
                        className="btn ghost small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'deny')}
                      >
                        {t('board.approvals.stop')}
                      </button>
                    </>
                  ) : a.kind === 'redmine' ? (
                    <>
                      <button
                        className="btn primary small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'allow')}
                      >
                        {t('board.approvals.confirm')}
                      </button>
                      <button
                        className="btn small"
                        disabled={busy}
                        onClick={() => setDraft(a.id)}
                      >
                        {t('common.edit')}
                      </button>
                      <button
                        className="btn ghost small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'deny')}
                      >
                        {t('common.cancel')}
                      </button>
                    </>
                  ) : a.kind === 'report' ? (
                    <button
                      className="btn ghost small"
                      disabled={busy}
                      onClick={() => void decide(a.id, 'allow')}
                    >
                      {t('board.approvals.read')}
                    </button>
                  ) : a.kind === 'digest' ? (
                    <DigestQuestions digest={a.id} />
                  ) : a.kind === 'secret' ? (
                    <SecretFileForm
                      id={a.id}
                      onDone={(n) => markDone(a.id, n)}
                    />
                  ) : a.kind === 'rule' ? (
                    <>
                      <button
                        className="btn primary small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'allow')}
                      >
                        {t('board.approvals.allowAlways')}
                      </button>
                      <button
                        className="btn ghost small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'deny')}
                      >
                        {t('board.approvals.dontSuggest')}
                      </button>
                    </>
                  ) : a.kind === 'tool' ? (
                    <>
                      <button
                        className="btn primary small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'allow')}
                      >
                        {t('board.approvals.allow')}
                      </button>
                      {a.canRemember && (
                        <button
                          className="btn small"
                          disabled={busy}
                          onClick={() => void decide(a.id, 'allow_always')}
                          title={a.rememberLabel?.length ? t('board.approvals.rememberTitle', { labels: a.rememberLabel.join(', ') }) : t('board.approvals.rememberTitleAny')}
                        >
                          {t('board.approvals.allowAlways')}
                        </button>
                      )}
                      <button
                        className="btn ghost small"
                        disabled={busy}
                        onClick={() => void decide(a.id, 'deny')}
                      >
                        {t('board.approvals.deny')}
                      </button>
                    </>
                  ) : (
                    <a
                      className="btn small"
                      href={a.url}
                      onClick={() => setOpen(false)}
                    >
                      {t('board.approvals.openAndReply')}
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
