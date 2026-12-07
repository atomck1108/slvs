import { useState } from 'react';
import type { LimitAccount, LimitWindow, LimitsInfo, ProjectInfo } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { useBothub } from '../desk.ts';
import { dateTime, relativeTime } from '../format.ts';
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
  if (ms <= 0) return 'уже сброшено';
  const h = Math.floor(ms / 3_600_000);
  const m = Math.round((ms % 3_600_000) / 60_000);
  if (h >= 24) return `через ${Math.floor(h / 24)} д ${h % 24} ч`;
  return h ? `через ${h} ч ${m} мин` : `через ${m} мин`;
}

/** Значок в шапке: загрузка самой нагруженной учётки за 5 ч и 7 дней. */
export function LimitsChip({ limits }: { limits: LimitsInfo | null }) {
  if (!limits) return null;
  if (!limits.ok || limits.accounts.length === 0) {
    return (
      <a
        className="limits-chip bad"
        href="#/limits"
        title={limits.error ?? 'Нет учёток в CLIProxy'}
      >
        <Icon name="gauge" />
        <span className="hide-sm">лимиты ?</span>
      </a>
    );
  }
  // Учётки с цифрами (живыми или последними известными) — вперёд; среди них самая нагруженная.
  const worst = [...limits.accounts].sort((a, b) => {
    const da = hasWindowData(windowsOf(a)) ? 1 : 0;
    const db = hasWindowData(windowsOf(b)) ? 1 : 0;
    return db - da || worstUtilization(windowsOf(b)) - worstUtilization(windowsOf(a));
  })[0];
  const t = tone(worst);
  const v5 = windowView(worst.fiveHour);
  const v7 = windowView(worst.sevenDay);
  const known = hasWindowData(windowsOf(worst));
  const show = (v: { pct: number | null; was: number | null }) => (v.pct !== null ? `${v.pct}%` : v.was !== null ? '0%' : '–');
  const stale = worst.stale && known;
  const since = worst.observedAt ? `, данные от ${relativeTime(worst.observedAt)}` : '';
  return (
    <a
      className={`limits-chip ${t}${stale ? ' stale' : ''}`}
      href="#/limits"
      title={`Лимиты подписок (${limits.accounts.length}): ${worst.label} — 5 ч ${show(v5)}, 7 дней ${show(v7)}${stale ? ` (последние известные${since})` : ''}`}
    >
      <Icon name="gauge" />
      <span>
        {stale ? '~' : ''}
        {show(v5)}
      </span>
      <span className="hide-sm muted">· 7д {show(v7)}</span>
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
        <strong>{p !== null ? `${p}%` : was !== null ? '0%' : 'нет данных'}</strong>
      </div>
      <div className="limit-bar">
        <span
          className={`limit-fill ${level}`}
          style={{ width: `${Math.min(100, p ?? 0)}%` }}
        />
      </div>
      <div className="muted small">
        {w.status && w.status !== 'allowed' ? `статус: ${w.status} · ` : ''}
        {was !== null ? `окно сброшено (было ${was}%) · ` : ''}
        {w.resetAt ? `сброс ${untilReset(w.resetAt)} (${dateTime(w.resetAt)})` : ''}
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
          <h1>Лимиты подписок</h1>
          <p className="muted">
            Учётки CLIProxy, через которые работает Claude. Цифры приходят с ответами модели: обновляются при каждом запросе.
            {bothub ? ' BotHub оплачивается по факту, у Cursor' : ' У Cursor'} — месячная квота в токенах.
          </p>
        </div>
        <button
          className="icon-btn"
          onClick={onRefresh}
          title="Обновить"
        >
          <Icon
            name="refresh"
            className={loading ? 'spin' : undefined}
          />
        </button>
      </header>
      {limits && !limits.ok && <div className="banner error">{limits.error}</div>}
      {limits?.ok && limits.accounts.length === 0 && <div className="empty-small">В CLIProxy нет учёток.</div>}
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
          const t = tone(a);
          const failedHour = a.recent.reduce((n, r) => n + r.failed, 0);
          const okHour = a.recent.reduce((n, r) => n + r.success, 0);
          return (
            <section
              key={a.id}
              className={`card limit-card ${t}`}
            >
              <h2 className="card-title">
                <span className={`source-dot ${t}`} />
                {a.label}
                <span className="chip tiny muted">{a.provider}</span>
              </h2>
              <div className="limit-status">
                {a.stale && hasWindowData(windowsOf(a)) && (
                  <span
                    className="chip tiny muted"
                    title="CLIProxy не прислал цифры (они приходят с ответами модели и пропадают при его перезапуске): показаны последние известные"
                  >
                    последние известные
                  </span>
                )}
                {a.disabled ? (
                  <span className="chip tiny warn">отключена в прокси</span>
                ) : (
                  <span className={`chip tiny ${a.status === 'allowed' ? 'ok' : 'warn'}`}>{a.status === 'allowed' ? 'работает' : (a.status ?? 'нет данных')}</span>
                )}
                {a.representative && (
                  <span className="muted small">ограничивает окно: {a.representative === 'five_hour' ? '5 часов' : a.representative === 'seven_day' ? '7 дней' : a.representative}</span>
                )}
              </div>
              <WindowBar
                label="5 часов"
                w={a.fiveHour}
              />
              <WindowBar
                label="7 дней"
                w={a.sevenDay}
              />
              {a.otherWindows?.map((w) => (
                <WindowBar
                  key={w.key}
                  label={w.key.replace(/^7d_(.*)$/, (_, m: string) => `7 дней · ${m.charAt(0).toUpperCase()}${m.slice(1)}`)}
                  w={w}
                />
              ))}
              <dl className="kv small">
                <dt>Докупка сверх лимита</dt>
                <dd>
                  {a.overage.status === 'rejected' ? 'выключена' : (a.overage.status ?? '—')}
                  {a.overage.reason ? ` (${a.overage.reason})` : ''}
                </dd>
                <dt>Запросов за час</dt>
                <dd>
                  {okHour} успешных{failedHour ? `, ${failedHour} с ошибкой` : ''}
                </dd>
                {a.failed > 0 && (
                  <>
                    <dt>Ошибок подряд</dt>
                    <dd>{a.failed}</dd>
                  </>
                )}
                {a.cooldowns.length > 0 && (
                  <>
                    <dt>Пауза</dt>
                    <dd>{a.cooldowns.map((c) => `${c.model ?? 'все модели'} до ${dateTime(c.until)}`).join('; ')}</dd>
                  </>
                )}
                <dt>{a.stale ? 'Последние цифры от' : 'Данные от'}</dt>
                <dd title={dateTime(a.observedAt)}>{a.observedAt ? relativeTime(a.observedAt) : 'запросов ещё не было'}</dd>
              </dl>
            </section>
          );
        })}
      </div>
    </div>
  );
}
