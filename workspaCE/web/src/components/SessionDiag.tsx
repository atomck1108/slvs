// Зависший ответ и журнал сессии: полоса «нет ответа модели» с повтором на другой модели и окно
// с хвостом журнала (`DATA_DIR/logs/sessions/…`). Серверная часть — desk-server/src/diag.rs.
import { useEffect, useRef, useState } from 'react';
import type { ChatItem, ModelsInfo, SessionLogTail, SessionState, UpstreamErrors } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { fmtDate, t, useLang } from '../i18n/index.ts';
import { Icon } from './Icon.tsx';
import { ModelPicker } from './ModelPicker.tsx';
import { loopDetail, loopTitle } from '../loopGuard.ts';
import { typingNow } from '../typing.ts';
import { runningTool, workPhase } from './stallPhase.ts';

/** Без событий модели дольше — «нет ответа модели N с». */
export const SILENT_AFTER = 45_000;
/** Дольше — полоса с действиями и ошибками CLIProxy. */
export const STALL_AFTER = 120_000;
/** Между шагами с инструментами модель думает дольше — молчание считается зависанием позже. */
export const TOOLS_QUIET = 120_000;
/** Ход застрял между инструментами: молчит дольше — полоса с действиями. */
export const TOOLS_STALL = 300_000;

function clock(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  const m = Math.floor(s / 60);
  return m ? `${m}:${String(s % 60).padStart(2, '0')}` : t('common.dur.s', { s });
}

function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    // Раз в секунду меняется только текст полосы; пока печатают — стоит (кадр — перерисовка всего окна).
    // Тик — на целой секунде таймлайна документа, там же, где шаги пульса и спиннеров (anim.ts):
    // одна перерисовка на всё, а не своя у таймера.
    let t = 0;
    const tick = () => {
      if (!typingNow()) setNow(Date.now());
      t = window.setTimeout(tick, 1001 - (performance.now() % 1000));
    };
    t = window.setTimeout(tick, 1001 - (performance.now() % 1000));
    return () => clearTimeout(t);
  }, [active]);
  return now;
}

/** Телефон: кнопка «⋯» компактной полосы — раскрывает подробности и смену модели слоем над полосой. */
function MoreToggle({ open, onToggle, label = '⋯' }: { open: boolean; onToggle: () => void; label?: string }) {
  return (
    <button
      className={`link-btn stall-more-btn${open ? ' on' : ''}`}
      onClick={onToggle}
      aria-expanded={open}
      title={open ? t('chat.diag.collapse') : t('chat.diag.details')}
    >
      {open ? '✕' : label}
    </button>
  );
}

/** Класс полосы: на телефоне компактная (строка-заголовок), раскрытая — с подробностями слоем над ней. */
const barClass = (base: string, compact: boolean, open: boolean) => `${base}${compact ? ' compact' : ''}${compact && open ? ' open' : ''}`;

/**
 * Что сейчас идёт в ходе: длинный инструмент — это не зависание. Смотрим ленту и вглубь — по
 * внутренним вызовам инструментов, а не только по последнему элементу.
 */

export function StallBar({
  sessionId,
  state,
  items,
  lastEventAt,
  agent,
  models,
  projectId,
  onLog,
  onNotify,
  compact = false,
}: {
  sessionId: string;
  state: SessionState;
  items: ChatItem[];
  /** Когда пришло последнее событие модели (дельта, элемент, activity), мс. */
  lastEventAt: number;
  agent: string;
  models: ModelsInfo | null;
  projectId: string;
  onLog: () => void;
  onNotify: (text: string, kind?: 'info' | 'error') => void;
  /** Телефон: строка-заголовок, подробности и действия — по «⋯». */
  compact?: boolean;
}) {
  const turn = state.turn;
  // Раскрыта на телефоне — до конца этого хода.
  const [openFor, setOpenFor] = useState<string | null>(null);
  const active = state.status === 'running' && !!turn;
  const now = useNow(active);
  const [upstream, setUpstream] = useState<UpstreamErrors | null>(null);
  useLang();
  const [busy, setBusy] = useState(false);
  const fetchedFor = useRef<string | null>(null);

  const started = turn ? Date.parse(turn.startedAt) : now;
  const last = Math.max(lastEventAt, started, turn?.firstEventAt ? Date.parse(turn.firstEventAt) : 0);
  const silent = now - last;
  const tool = runningTool(items, now);
  const phase = workPhase(items, turn?.firstEventAt);
  // Последним было инструментальное событие — модель думает над результатом: это работа, а не «нет
  // ответа модели». Такой тишине свой срок, но отсрочка не бесконечна — зависание всё равно видно.
  const tools = phase === 'tools';
  const quiet = silent >= (tools ? TOOLS_QUIET : SILENT_AFTER) && !tool && !turn?.compacting;
  // Сжатие контекста идёт минутами без событий — это работа, а не зависание (повторы запроса — всё же видно).
  const compacting = !!turn?.compacting;
  const stalled = active && !tool && (compacting ? !!turn?.retry && silent >= SILENT_AFTER : silent >= (tools ? TOOLS_STALL : STALL_AFTER) || (!!turn?.retry && silent >= SILENT_AFTER));

  // Ошибки CLIProxy за этот ход — один раз, когда ход признан зависшим.
  useEffect(() => {
    if (!stalled || !turn || fetchedFor.current === turn.startedAt) return;
    fetchedFor.current = turn.startedAt;
    api<UpstreamErrors>(`/api/claude/sessions/${sessionId}/upstream`)
      .then(setUpstream)
      .catch((e: unknown) => setUpstream({ ok: false, error: errorText(e), since: 0, errorLogs: [], lines: [], hint: null }));
  }, [stalled, turn, sessionId]);
  useEffect(() => {
    if (!active) setUpstream(null);
  }, [active]);

  if (!active || !turn) return null;

  const retry = async (model: string) => {
    setBusy(true);
    try {
      const r = await api<{ sent: number }>(`/api/claude/sessions/${sessionId}/retry`, { json: { model: model || null } });
      onNotify(t('chat.diag.retried', { model: model || t('chat.diag.defaultModelGen'), sent: r.sent }), 'info');
    } catch (e) {
      onNotify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };
  const interrupt = () =>
    void api(`/api/claude/sessions/${sessionId}/interrupt`, { json: {} }).catch((e: unknown) => onNotify(errorText(e), 'error'));

  const r = turn.retry;
  const retryText = r
    ? `${t('chat.diag.cliRetries')}${r.status ? `: ${r.status}` : ''} ${r.error ? `(${r.error})` : ''}, ${t('chat.diag.attempt', { attempt: r.attempt, max: r.maxRetries })}${r.waitedMs ? `, ${t('chat.diag.waited', { time: clock(r.waitedMs) })}` : ''}`
    : null;

  const elapsed = t('chat.diag.working', { agent, time: clock(now - started) });
  let line: string;
  if (compacting) line = `${elapsed} · ${t('chat.diag.compacting')}`;
  else if (tool) line = `${elapsed} · ${t('chat.diag.running', { tool })}`;
  else if (quiet) line = `${elapsed} · ${t('chat.diag.noReply', { time: clock(silent) })}`;
  else if (tools) line = `${elapsed} · ${t('chat.diag.thinking', { time: clock(silent) })}`;
  else line = `${elapsed}${turn.firstTokenAt ? '' : ` · ${t('chat.diag.waitFirst')}`}`;

  const open = openFor === turn.startedAt;
  const more = !!(retryText || turn.error) || stalled;
  return (
    <div className={barClass(`stall-bar${stalled ? ' stalled' : quiet ? ' silent' : ''}`, compact, open)}>
      <div className="stall-line">
        <Icon name={stalled ? 'stop' : 'history'} />
        <span className="stall-text">
          <span>{line}</span>
          {turn.messages > 1 && <span className="muted"> · {t('chat.diag.messagesInTurn', { n: turn.messages })}</span>}
        </span>
        {compact && stalled && (
          <button
            className="btn small"
            onClick={interrupt}
            disabled={busy}
          >
            {t('chat.diag.interrupt')}
          </button>
        )}
        <button
          className="link-btn"
          onClick={onLog}
          title={t('chat.diag.logTitleStall')}
        >
          {t('chat.diag.logShort')}
        </button>
        {compact && more && (
          <MoreToggle
            open={open}
            onToggle={() => setOpenFor(open ? null : turn.startedAt)}
          />
        )}
      </div>
      {(!compact || open) && more && (
      <div className="stall-more">
      {(retryText || turn.error) && (
        <div className="stall-detail">
          {retryText && <div>{retryText}</div>}
          {turn.error && <div className="stall-error">{turn.error}</div>}
        </div>
      )}
      {stalled && (
        <>
          {upstream && (
            <div className="stall-detail">
              {upstream.error && <div className="muted">{upstream.error}</div>}
              {upstream.errorLogs.map((l) => (
                <details key={l.name}>
                  <summary>
                    CLIProxy: {l.name} ({fmtDate(l.modified * 1000, { timeStyle: 'medium' })})
                  </summary>
                  <pre className="stall-pre">{l.excerpt}</pre>
                </details>
              ))}
              {upstream.lines.length > 0 && (
                <details open={!upstream.errorLogs.length}>
                  <summary>{t('chat.diag.proxyLog', { n: upstream.lines.length })}</summary>
                  <pre className="stall-pre">{upstream.lines.slice(-12).join('\n')}</pre>
                </details>
              )}
              {upstream.ok && !upstream.errorLogs.length && !upstream.lines.length && (
                <div className="muted">{t('chat.diag.proxyNoErrors')}</div>
              )}
              {upstream.hint && <div className="muted">{upstream.hint}</div>}
            </div>
          )}
          <div className="stall-actions">
            {!compact && (
              <button
                className="btn small"
                onClick={interrupt}
                disabled={busy}
              >
                {t('chat.diag.interrupt')}
              </button>
            )}
            <span className="muted small">{t('chat.diag.changeAndRetry')}</span>
            <ModelPicker
              info={models}
              value=""
              onChange={(m) => void retry(m)}
              projectId={projectId}
              defaultLabel={t('chat.diag.defaultModel')}
              title={t('chat.diag.retryTitleStall')}
            />
          </div>
        </>
      )}
      </div>
      )}
    </div>
  );
}

/** У провайдера кончились деньги или квота (`SessionState.exhausted`): повторять бесполезно —
 * пополнить или сменить модель и повторить неотвеченное. */
export function ExhaustedBar({
  sessionId,
  state,
  models,
  projectId,
  onNotify,
  compact = false,
}: {
  sessionId: string;
  state: SessionState;
  models: ModelsInfo | null;
  projectId: string;
  onNotify: (text: string, kind?: 'info' | 'error') => void;
  /** Телефон: строка-заголовок, подробности и смена модели — по кнопке. */
  compact?: boolean;
}) {
  useLang();
  const [busy, setBusy] = useState(false);
  const [open, setOpen] = useState(false);
  const e = state.exhausted;
  if (!e) return null;
  const fix = e.kind === 'quota' ? t('chat.diag.fixQuota') : e.kind === 'no_auth' ? t('chat.diag.fixAuth') : t('chat.diag.fixTopUp');
  const retry = async (model: string) => {
    setBusy(true);
    try {
      const r = await api<{ sent: number }>(`/api/claude/sessions/${sessionId}/retry`, { json: { model: model || null } });
      onNotify(t('chat.diag.retried', { model: model || t('chat.diag.defaultModelGen'), sent: r.sent }), 'info');
    } catch (err) {
      onNotify(errorText(err), 'error');
    } finally {
      setBusy(false);
    }
  };
  // Модели того же исчерпанного провайдера в выборе не помогут — их видно, но помечены.
  return (
    <div className={barClass('stall-bar stalled exhausted-bar', compact, open)}>
      <div className="stall-line">
        <Icon name="stop" />
        <strong className="stall-text">
          {e.label}: {e.reason} — {fix}
        </strong>
        {compact && (
          <MoreToggle
            open={open}
            onToggle={() => setOpen(!open)}
            label={t('chat.stop.switch')}
          />
        )}
      </div>
      {(!compact || open) && (
      <div className="stall-more">
      {compact && (
        <strong className="stall-full">
          {e.label}: {e.reason} — {fix}
        </strong>
      )}
      <div className="stall-detail">
        <div className="stall-error">{e.detail}</div>
      </div>
      <div className="stall-actions">
        <span className="muted small">{t('chat.diag.changeAndRetry')}</span>
        <ModelPicker
          info={models}
          value=""
          onChange={(m) => void retry(m)}
          projectId={projectId}
          defaultLabel={t('chat.diag.defaultModel')}
          title={t('chat.diag.retryTitleExhausted')}
        />
        {busy && <span className="muted small">…</span>}
      </div>
      </div>
      )}
    </div>
  );
}

/** Модель в ходе повторяет одно и то же (`SessionState.loopAlert`): прервать, сменить модель и
 * повторить, открыть журнал. Висит до следующего хода; «Скрыть» убирает её только здесь. */
export function LoopBar({
  sessionId,
  state,
  models,
  projectId,
  onLog,
  onNotify,
  compact = false,
}: {
  sessionId: string;
  state: SessionState;
  models: ModelsInfo | null;
  projectId: string;
  onLog: () => void;
  onNotify: (text: string, kind?: 'info' | 'error') => void;
  /** Телефон: строка-заголовок с «Прервать»/«Журнал»/«Скрыть», пояснение и смена модели — по «⋯». */
  compact?: boolean;
}) {
  useLang();
  const [busy, setBusy] = useState(false);
  const [hidden, setHidden] = useState<string | null>(null);
  const [openFor, setOpenFor] = useState<string | null>(null);
  const a = state.loopAlert;
  if (!a || hidden === a.at) return null;
  const running = state.status === 'running' && !!state.turn;
  const retry = async (model: string) => {
    setBusy(true);
    try {
      const r = await api<{ sent: number }>(`/api/claude/sessions/${sessionId}/retry`, { json: { model: model || null } });
      onNotify(t('chat.diag.retried', { model: model || t('chat.diag.defaultModelGen'), sent: r.sent }), 'info');
    } catch (err) {
      onNotify(errorText(err), 'error');
    } finally {
      setBusy(false);
    }
  };
  const interrupt = () =>
    void api(`/api/claude/sessions/${sessionId}/interrupt`, { json: {} }).catch((e: unknown) => onNotify(errorText(e), 'error'));
  const open = openFor === a.at;
  return (
    <div className={barClass('stall-bar stalled loop-bar', compact, open)}>
      <div className="stall-line">
        <Icon name="stop" />
        <strong className="stall-text">{loopTitle(a)}</strong>
        {compact && running && (
          <button
            className="btn small"
            onClick={interrupt}
            disabled={busy}
          >
            {t('chat.diag.interrupt')}
          </button>
        )}
        <button
          className="link-btn"
          onClick={onLog}
          title={t('chat.diag.logTitleLoop')}
        >
          {t('chat.diag.logShort')}
        </button>
        {!running && (
          <button
            className="link-btn"
            onClick={() => setHidden(a.at)}
          >
            {t('common.hide')}
          </button>
        )}
        {compact && (
          <MoreToggle
            open={open}
            onToggle={() => setOpenFor(open ? null : a.at)}
          />
        )}
      </div>
      {(!compact || open) && (
      <div className="stall-more">
      {compact && <strong className="stall-full">{loopTitle(a)}</strong>}
      <div className="stall-detail">
        <div className="stall-error">{loopDetail(a, running)}</div>
      </div>
      <div className="stall-actions">
        {running && !compact && (
          <button
            className="btn small"
            onClick={interrupt}
            disabled={busy}
          >
            {t('chat.diag.interrupt')}
          </button>
        )}
        <span className="muted small">{t('chat.diag.changeAndRetry')}</span>
        <ModelPicker
          info={models}
          value=""
          onChange={(m) => void retry(m)}
          projectId={projectId}
          defaultLabel={t('chat.diag.defaultModel')}
          title={t('chat.diag.retryTitleLoop')}
        />
        {busy && <span className="muted small">…</span>}
      </div>
      </div>
      )}
    </div>
  );
}

export function LogDialog({ sessionId, onClose, onNotify }: { sessionId: string; onClose: () => void; onNotify: (text: string, kind?: 'info' | 'error') => void }) {
  useLang();
  const dialog = useRef<HTMLDialogElement>(null);
  const [log, setLog] = useState<SessionLogTail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const pre = useRef<HTMLPreElement>(null);
  const load = () =>
    api<SessionLogTail>(`/api/claude/sessions/${sessionId}/log?tail=131072`)
      .then((l) => {
        setLog(l);
        setError(null);
      })
      .catch((e: unknown) => setError(errorText(e)));
  useEffect(() => {
    dialog.current?.showModal();
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessionId]);
  useEffect(() => {
    if (pre.current) pre.current.scrollTop = pre.current.scrollHeight;
  }, [log]);
  const openDir = () =>
    void api(`/api/claude/sessions/${sessionId}/log/open`, { json: {} }).catch((e: unknown) => onNotify(errorText(e), 'error'));
  return (
    <dialog
      ref={dialog}
      className="dialog log-dialog"
      onClose={onClose}
    >
      <h2>{t('chat.head.log')}</h2>
      <div className="muted small log-path">
        {log?.path ?? (log ? t('chat.diag.noLog') : t('common.loading'))}
        {log && (
          <>
            <br />
            {t('chat.diag.serverLog', { path: log.serverLog })}
          </>
        )}
      </div>
      {error && <div className="banner error">{error}</div>}
      <pre
        ref={pre}
        className="log-text"
      >
        {log?.text || ''}
      </pre>
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => void load()}
        >
          {t('common.refresh')}
        </button>
        <button
          className="btn"
          onClick={openDir}
        >
          {t('chat.diag.openFolder')}
        </button>
        <button
          className="btn primary"
          onClick={() => dialog.current?.close()}
        >
          {t('common.close')}
        </button>
      </div>
    </dialog>
  );
}
