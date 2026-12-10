import { useState } from 'react';
import type { LimitAccount, LimitWindow, LimitsInfo, ProjectInfo } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { useBothub } from '../desk.ts';
import { dateTime, relativeTime } from '../format.ts';
import { t } from '../i18n/index.ts';
import { hasWindowData, windowView, worstUtilization } from '../limitsStale.ts';
import { Icon } from './Icon.tsx';
import { BothubCard, CursorCard } from './UsageCards.tsx';
import { ClaudeStopLines } from './ClaudeStop.tsx';
import { WebSearchCard } from './WebSearchCard.tsx';
import { FailoverLog } from './Failover.tsx';
import { DigestsCard } from './Digests.tsx';
import { useVisibleInterval } from '../useVisibleInterval.ts';

/** Лимиты подписок обновляются раз в минуту и по событиям панели. */
export function useLimits(tick: number) {
  const [beat, setBeat] = useState(0);
  useVisibleInterval(() => setBeat((b) => b + 1), 60_000);
  return useApi<LimitsInfo>('/api/limits', tick + beat);
}

const windowsOf = (a: LimitAccount): LimitWindow[] => [a.fiveHour, a.sevenDay, ...(a.otherWindows ?? [])];

function tone(account: LimitAccount): 'ok' | 'warn' | 'bad' {
  if (account.disabled || (account.status && account.status !== 'allowed') || account.cooldowns.length) return 'bad';
  const worst = worstUtilization(windowsOf(account));
  if (worst >= 0.9) return 'bad';
  if (worst >= 0.7) return 'warn';
  return 'ok';
}

/** «через 2 ч 15 мин» до сброса окна. */
function untilReset(iso: string | null): string {
  if (!iso) return '';
  const ms = Date.parse(iso) - Date.now();
  if (ms <= 0) return t('stats.limits.alreadyReset');
  const h = Math.floor(ms / 3_600_000);
  const m = Math.round((ms % 3_600_000) / 60_000);
  if (h >= 24) return t('stats.limits.inDays', { d: Math.floor(h / 24), h: h % 24 });
  return h ? t('stats.limits.inHours', { h, m }) : t('stats.limits.inMinutes', { m });
}

/** Значок в шапке: загрузка самой нагруженной учётки за 5 ч и 7 дней. */
export function LimitsChip({ limits }: { limits: LimitsInfo | null }) {
  if (!limits) return null;
  if (!limits.ok || limits.accounts.length === 0) {
    return (
      <a
        className="limits-chip bad"
        href="#/limits"
        title={limits.error ?? t('stats.limits.noAccountsTitle')}
      >
        <Icon name="gauge" />
        <span className="hide-sm">{t('stats.limits.chipUnknown')}</span>
      </a>
    );
  }
  // Учётки с цифрами (живыми или последними известными) — вперёд; среди них самая нагруженная.
  const worst = [...limits.accounts].sort((a, b) => {
    const da = hasWindowData(windowsOf(a)) ? 1 : 0;
    const db = hasWindowData(windowsOf(b)) ? 1 : 0;
    return db - da || worstUtilization(windowsOf(b)) - worstUtilization(windowsOf(a));
  })[0];
  const level = tone(worst);
  const v5 = windowView(worst.fiveHour);
  const v7 = windowView(worst.sevenDay);
  const known = hasWindowData(windowsOf(worst));
  const show = (v: { pct: number | null; was: number | null }) => (v.pct !== null ? `${v.pct}%` : v.was !== null ? '0%' : '–');
  const stale = worst.stale && known;
  const since = worst.observedAt ? t('stats.limits.dataFrom', { when: relativeTime(worst.observedAt) }) : '';
  return (
    <a
      className={`limits-chip ${level}${stale ? ' stale' : ''}`}
      href="#/limits"
      title={t('stats.limits.chipTitle', { n: limits.accounts.length, label: worst.label, h5: show(v5), d7: show(v7) }) + (stale ? t('stats.limits.chipStale', { since }) : '')}
    >
      <Icon name="gauge" />
      <span>
        {stale ? '~' : ''}
        {show(v5)}
      </span>
      <span className="hide-sm muted">· {t('stats.limits.chip7d', { v: show(v7) })}</span>
    </a>
  );
}

function WindowBar({ label, w }: { label: string; w: LimitWindow }) {
  const { pct: p, was } = windowView(w);
  const level = p === null ? '' : p >= 90 ? 'bad' : p >= 70 ? 'warn' : 'ok';
  return (
    <div className="limit-window">
      <div className="limit-row">
        <span>{label}</span>
        <strong>{p !== null ? `${p}%` : was !== null ? '0%' : t('stats.limits.noData')}</strong>
      </div>
      <div className="limit-bar">
        <span
          className={`limit-fill ${level}`}
          style={{ width: `${Math.min(100, p ?? 0)}%` }}
        />
      </div>
      <div className="muted small">
        {w.status && w.status !== 'allowed' ? t('stats.limits.status', { status: w.status }) : ''}
        {was !== null ? t('stats.limits.windowReset', { was }) : ''}
        {w.resetAt ? t('stats.limits.resetAt', { until: untilReset(w.resetAt), date: dateTime(w.resetAt) }) : ''}
      </div>
    </div>
  );
}

export function LimitsView({
  limits,
  loading,
  onRefresh,
  usageTick,
  projects,
}: {
  limits: LimitsInfo | null;
  loading: boolean;
  onRefresh: () => void;
  usageTick: number;
  projects: ProjectInfo[];
}) {
  const bothub = useBothub();
  return (
    <div className="page limits-page">
      <header className="page-head">
        <div>
          <h1>{t('stats.limits.title')}</h1>
          <p className="muted">
            {t('stats.limits.intro')} {bothub ? t('stats.limits.introBothub') : t('stats.limits.introCursor')}
          </p>
        </div>
        <button
          className="icon-btn"
          onClick={onRefresh}
          title={t('common.refresh')}
        >
          <Icon
            name="refresh"
            className={loading ? 'spin' : undefined}
          />
        </button>
      </header>
      {limits && !limits.ok && <div className="banner error">{limits.error}</div>}
      {limits?.ok && limits.accounts.length === 0 && <div className="empty-small">{t('stats.limits.noAccounts')}</div>}
      <ClaudeStopLines />
      <div className="limits-grid">
        <FailoverLog />
        <DigestsCard />
        {bothub && (
          <BothubCard
            tick={usageTick}
            projects={projects}
          />
        )}
        <CursorCard tick={usageTick} />
        <WebSearchCard tick={usageTick} />
        {limits?.accounts.map((a) => {
          const lv = tone(a);
          const failedHour = a.recent.reduce((n, r) => n + r.failed, 0);
          const okHour = a.recent.reduce((n, r) => n + r.success, 0);
          return (
            <section
              key={a.id}
              className={`card limit-card ${lv}`}
            >
              <h2 className="card-title">
                <span className={`source-dot ${lv}`} />
                {a.label}
                <span className="chip tiny muted">{a.provider}</span>
              </h2>
              <div className="limit-status">
                {a.stale && hasWindowData(windowsOf(a)) && (
                  <span
                    className="chip tiny muted"
                    title={t('stats.limits.staleTip')}
                  >
                    {t('stats.limits.stale')}
                  </span>
                )}
                {a.disabled ? (
                  <span className="chip tiny warn">{t('stats.limits.disabled')}</span>
                ) : (
                  <span className={`chip tiny ${a.status === 'allowed' ? 'ok' : 'warn'}`}>{a.status === 'allowed' ? t('stats.limits.working') : (a.status ?? t('stats.limits.noData'))}</span>
                )}
                {a.representative && (
                  <span className="muted small">{t('stats.limits.limitingWindow', { w: a.representative === 'five_hour' ? t('stats.limits.w5h') : a.representative === 'seven_day' ? t('stats.limits.w7d') : a.representative })}</span>
                )}
              </div>
              <WindowBar
                label={t('stats.limits.w5h')}
                w={a.fiveHour}
              />
              <WindowBar
                label={t('stats.limits.w7d')}
                w={a.sevenDay}
              />
              {a.otherWindows?.map((w) => (
                <WindowBar
                  key={w.key}
                  label={w.key.replace(/^7d_(.*)$/, (_, m: string) => `${t('stats.limits.w7d')} · ${m.charAt(0).toUpperCase()}${m.slice(1)}`)}
                  w={w}
                />
              ))}
              <dl className="kv small">
                <dt>{t('stats.limits.overage')}</dt>
                <dd>
                  {a.overage.status === 'rejected' ? t('stats.limits.overageOff') : (a.overage.status ?? '—')}
                  {a.overage.reason ? ` (${a.overage.reason})` : ''}
                </dd>
                <dt>{t('stats.limits.requestsHour')}</dt>
                <dd>
                  {t('stats.limits.okCount', { n: okHour })}{failedHour ? t('stats.limits.failedCount', { n: failedHour }) : ''}
                </dd>
                {a.failed > 0 && (
                  <>
                    <dt>{t('stats.limits.failedInRow')}</dt>
                    <dd>{a.failed}</dd>
                  </>
                )}
                {a.cooldowns.length > 0 && (
                  <>
                    <dt>{t('stats.limits.pause')}</dt>
                    <dd>{a.cooldowns.map((c) => t('stats.limits.cooldownUntil', { model: c.model ?? t('stats.limits.allModels'), date: dateTime(c.until) })).join('; ')}</dd>
                  </>
                )}
                <dt>{a.stale ? t('stats.limits.lastFigures') : t('stats.limits.dataFromLabel')}</dt>
                <dd title={dateTime(a.observedAt)}>{a.observedAt ? relativeTime(a.observedAt) : t('stats.limits.noRequests')}</dd>
              </dl>
            </section>
          );
        })}
      </div>
    </div>
  );
}
