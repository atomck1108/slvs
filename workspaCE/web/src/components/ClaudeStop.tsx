import { useCallback, useEffect, useState } from 'react';
import type { ClaudeStopAccount, ClaudeStopStatus, ModelEntry } from '../../../shared/types.ts';
import { api, errorText, useApi, useDeskEvents } from '../api.ts';
import { useDesk } from '../desk.ts';
import { dateTime } from '../format.ts';
import { fmtDate, t, tMap, useLang } from '../i18n/index.ts';
import { Icon } from './Icon.tsx';
import { isClaudeSubscription } from '../agent.ts';
import { useVisibleInterval } from '../useVisibleInterval.ts';

/** Остановка Claude на пороге лимита (`/api/claude/stop`): обновляется по событию `claude-stop` и раз в минуту (вкладка на экране). */
export function useClaudeStop() {
  const [tick, setTick] = useState(0);
  useDeskEvents((e) => {
    if (e.type === 'claude-stop' || e.type === 'sessions-changed') setTick((t) => t + 1);
  });
  useVisibleInterval(() => setTick((x) => x + 1), 60_000);
  return useApi<ClaudeStopStatus>('/api/claude/stop', tick);
}

const hhmm = (iso: string | null) =>
  iso ? fmtDate(iso, { hour: '2-digit', minute: '2-digit' }) : t('chat.stop.resetWord');

/** Ход этой модели платится подпиской Claude (как `is_claude_subscription` на сервере). */
export const isClaudeModel = isClaudeSubscription;

/** Отправка в чат: если Claude остановлен, сервер отвечает 409 и ставит сообщение в очередь. */
/** `sessionId` — куда ушло сообщение: у куратора это может быть новая сессия (поднят закрытый, новая часть разговора). */
export async function sendClaudeMessage(id: string, json: unknown): Promise<{ queued: boolean; text?: string; sessionId?: string }> {
  const res = await fetch(`/api/claude/sessions/${id}/message`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(json),
  });
  const data = (await res.json().catch(() => null)) as { error?: string; claudeStop?: boolean; queued?: boolean; sessionId?: string } | null;
  if (res.status === 409 && data?.claudeStop) {
    window.dispatchEvent(new Event('desk:claude-stop'));
    if (data.queued) return { queued: true, text: data.error };
    throw new Error(data.error ?? t('chat.stop.stopped'));
  }
  if (res.status === 401) window.dispatchEvent(new Event('desk:unpaired'));
  if (!res.ok) throw new Error(data?.error ?? `HTTP ${res.status}`);
  return { queued: false, sessionId: data?.sessionId };
}

/** Значок в шапке: «Claude остановлен (95 %)». */
export function ClaudeStopBadge() {
  useLang();
  const stop = useClaudeStop();
  const s = stop.data;
  if (!s?.stopped) return null;
  return (
    <a
      className="limits-chip bad claude-stop-badge"
      href="#/limits"
      title={`${t('chat.stop.badgeTitle', { stopAt: s.stopAt, time: hhmm(s.until) })}${s.queue.length ? t('chat.stop.badgeQueue', { n: s.queue.length }) : ''}`}
    >
      <Icon name="stop" />
      <span>{t('chat.stop.badge', { stopAt: s.stopAt })}</span>
    </a>
  );
}

/** Баннер над полем ввода в чате с моделью Claude, пока Claude остановлен или чат ждёт продолжения. */
export function ClaudeStopBanner({
  sessionId,
  model,
  models,
  onChangeModel,
  onNotify,
}: {
  sessionId: string | null;
  model: string | null;
  models: ModelEntry[] | undefined;
  onChangeModel: (model: string) => void;
  onNotify: (text: string, tone?: 'info' | 'error') => void;
}) {
  useLang();
  const stop = useClaudeStop();
  const [confirm, setConfirm] = useState(false);
  const [picking, setPicking] = useState(false);
  const [busy, setBusy] = useState(false);
  const { reload } = stop;
  useEffect(() => {
    const h = () => void reload();
    window.addEventListener('desk:claude-stop', h);
    return () => window.removeEventListener('desk:claude-stop', h);
  }, [reload]);
  const act = useCallback(
    async (action: 'cancel' | 'continue') => {
      if (!sessionId) return;
      setBusy(true);
      try {
        await api(`/api/claude/stop/sessions/${sessionId}`, { json: { action } });
        onNotify(action === 'cancel' ? t('chat.stop.wontResume') : t('chat.stop.bypassSent'));
        setConfirm(false);
        void reload();
      } catch (e) {
        onNotify(errorText(e), 'error');
      } finally {
        setBusy(false);
      }
    },
    [sessionId, onNotify, reload],
  );
  const s = stop.data;
  if (!s || !isClaudeModel(model)) return null;
  const pending = sessionId ? s.queue.find((p) => p.sessionId === sessionId) : undefined;
  if (!s.stopped && !pending) return null;
  const others = (models ?? []).filter((m) => !isClaudeModel(m.id) && m.available);
  return (
    <div className="banner warn claude-stop-banner">
      <div className="claude-stop-text">
        <Icon name="stop" />
        <div>
          {s.stopped ? (
            <strong>
              {t('chat.stop.limit', { stopAt: s.stopAt, time: hhmm(s.until) })}
            </strong>
          ) : (
            <strong>{t('chat.stop.limitReset')}</strong>
          )}
          {pending ? (
            <div className="small">
              {pending.kind === 'interrupted' ? `${t('chat.stop.interrupted')} ` : `${t('chat.stop.queued', { text: pending.message?.displayText ?? '' })} `}
              {s.autoResume ? t('chat.stop.autoResume', { time: hhmm(s.until) }) : ''}
            </div>
          ) : (
            <div className="small">{t('chat.stop.noNewTurns')}</div>
          )}
        </div>
      </div>
      <div className="claude-stop-actions">
        {picking ? (
          <select
            className="select small"
            autoFocus
            defaultValue=""
            onChange={(e) => {
              if (e.target.value) onChangeModel(e.target.value);
              setPicking(false);
            }}
          >
            <option value="">{t('chat.stop.nonClaude')}</option>
            {others.map((m) => (
              <option
                key={m.id}
                value={m.id}
              >
                {m.label ?? m.id}
              </option>
            ))}
          </select>
        ) : (
          <button
            className="btn small"
            onClick={() => setPicking(true)}
            disabled={!others.length}
            title={others.length ? t('chat.stop.switchTitle') : t('chat.stop.noOthers')}
          >
            {t('chat.stop.switch')}
          </button>
        )}
        {pending && (
          <button
            className="btn small"
            disabled={busy}
            onClick={() => void act('cancel')}
          >
            {t('chat.stop.dontResume')}
          </button>
        )}
        {pending &&
          (confirm ? (
            <span className="claude-stop-confirm">
              <span className="small">{t('chat.stop.confirm', { stopAt: s.stopAt })}</span>
              <button
                className="btn small primary"
                disabled={busy}
                onClick={() => void act('continue')}
              >
                {t('chat.stop.yesSend')}
              </button>
              <button
                className="btn small"
                onClick={() => setConfirm(false)}
              >
                {t('common.no')}
              </button>
            </span>
          ) : (
            <button
              className="btn small"
              disabled={busy}
              onClick={() => setConfirm(true)}
              title={t('chat.stop.bypassTitle')}
            >
              {s.stopped ? t('chat.composer.sendAnyway') : t('chat.stop.continueNow')}
            </button>
          ))}
      </div>
    </div>
  );
}

const STATE_TEXT: Record<ClaudeStopAccount['state'], string> = tMap({
  ok: 'chat.stop.state.ok',
  stopped: 'chat.stop.state.stopped',
  gate: 'chat.stop.state.gate',
  owner_disabled: 'chat.stop.state.ownerDisabled',
  snoozed: 'chat.stop.state.snoozed',
});

/** Строки «Лимиты»: по учётке Claude — состояние, порог, когда продолжится, кнопки. */
export function ClaudeStopLines() {
  useLang();
  const { notify: onNotify } = useDesk();
  const stop = useClaudeStop();
  const s = stop.data;
  if (!s || !s.accounts.length) return null;
  const action = async (id: string, act: 'resume' | 'snooze') => {
    try {
      await api(`/api/claude/stop/accounts/${encodeURIComponent(id)}`, { json: { action: act } });
      void stop.reload();
    } catch (e) {
      onNotify(errorText(e), 'error');
    }
  };
  return (
    <section className="card claude-stop-card">
      <h2 className="card-title">
        <Icon name="stop" />
        {t('chat.stop.title', { stopAt: s.stopAt })}{!s.enabled && <span className="chip tiny muted">{t('chat.stop.disabled')}</span>}
        {s.stopped && <span className="chip tiny bad">{t('chat.stop.stoppedUntil', { time: hhmm(s.until) })}</span>}
      </h2>
      <div className="claude-stop-lines">
        {s.accounts.map((a) => (
          <div
            key={a.id}
            className={`claude-stop-line ${a.state}`}
          >
            <div>
              <strong>{a.label}</strong>
              <span className="muted small"> · {STATE_TEXT[a.state]}</span>
              <div className="small muted">
                {a.top ? t('chat.stop.ofThreshold', { label: a.top.label, percent: Math.round(a.top.percent), stopAt: s.stopAt }) : t('chat.stop.threshold', { stopAt: s.stopAt })}
                {a.resumeAt ? ` · ${t('chat.stop.resumesAt', { time: dateTime(a.resumeAt) })}` : ''}
                {a.snoozeUntil && !a.resumeAt ? ` · ${t('chat.stop.noStopUntil', { time: dateTime(a.snoozeUntil) })}` : ''}
                {a.proxyError ? ` · CLIProxy: ${a.proxyError}` : ''}
              </div>
            </div>
            {(a.state === 'stopped' || a.state === 'gate') && (
              <div className="claude-stop-actions">
                <button
                  className="btn small"
                  onClick={() => void action(a.id, 'resume')}
                  title={t('chat.stop.resumeTitle')}
                >
                  {t('chat.stop.resumeNow')}
                </button>
                <button
                  className="btn small"
                  onClick={() => void action(a.id, 'snooze')}
                >
                  {t('chat.stop.snooze')}
                </button>
              </div>
            )}
          </div>
        ))}
      </div>
      {s.queue.length > 0 && (
        <div className="small muted">
          {t('chat.stop.afterReset', { list: s.queue.map((p) => `«${p.title}»`).join(', ') })}
          {s.resuming ? ` ${t('chat.stop.resuming')}` : ''}
        </div>
      )}
    </section>
  );
}
