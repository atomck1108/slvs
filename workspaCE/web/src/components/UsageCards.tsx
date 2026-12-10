import type {
  BothubGroup,
  BothubTotals,
  BothubUsageRecord,
  BothubUsageSummary,
  CursorUsageSummary,
  ProjectInfo,
  TokenGroup,
  TokenTotals,
} from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { dateTime, formatAmount, formatBothubSpend, formatTokens, relativeTime } from '../format.ts';
import { t, tMap } from '../i18n/index.ts';

const ATTRIBUTION: Record<BothubUsageRecord['attribution'], string> = tMap({
  header: 'stats.usage.attr.header',
  single: 'stats.usage.attr.single',
  project: 'stats.usage.attr.project',
  none: 'stats.usage.attr.none',
});

function tokensTitle(tot: { promptTokens?: number; completionTokens?: number }): string {
  return t('stats.usage.tokensIO', { input: formatTokens(tot.promptTokens ?? 0), output: formatTokens(tot.completionTokens ?? 0) });
}

function BothubGroups({ title, groups, s }: { title: string; groups: BothubGroup[]; s: BothubUsageSummary }) {
  if (!groups.length) return null;
  return (
    <>
      <h3 className="usage-sub">{title}</h3>
      <table className="usage-table small">
        <tbody>
          {groups.slice(0, 8).map((g) => (
            <tr key={g.key || '—'}>
              <td className={g.key ? '' : 'muted'}>{g.label}</td>
              <td className="num muted">{g.requests}</td>
              <td
                className="num"
                title={tokensTitle(g)}
              >
                {formatBothubSpend(g, s)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}

function recordSpend(r: BothubUsageRecord, s: BothubUsageSummary): string {
  if (r.caps !== undefined) return `${formatAmount(r.caps)} ${s.capsLabel}`;
  if (r.cost !== undefined) return formatAmount(r.cost);
  return r.status >= 400 ? `HTTP ${r.status}` : '—';
}

/** Карточка BotHub на странице «Лимиты»: оплата по факту, без процентов. */
export function BothubCard({ tick, projects }: { tick: number; projects: ProjectInfo[] }) {
  const { data: s, error } = useApi<BothubUsageSummary>('/api/bothub/usage', tick);
  if (error) return null; // TS-сервер этого маршрута не знает
  if (!s) return null;
  const name = (id?: string) => (id ? (projects.find((p) => p.id === id)?.name ?? id) : t('stats.usage.undetermined'));
  const period = (label: string, tot: BothubTotals) => (
    <div className="usage-period">
      <span className="muted small">{label}</span>
      <strong title={tokensTitle(tot)}>{formatBothubSpend(tot, s)}</strong>
      <span className="muted small">{t('stats.usage.requests', { n: tot.requests })}</span>
    </div>
  );
  return (
    <section className="card limit-card usage-card">
      <h2 className="card-title">
        <span className="source-dot ok" />
        BotHub
        <span className="chip tiny muted">{s.modelPrefix}*</span>
        <span className="chip tiny">{t('stats.usage.payg')}</span>
      </h2>
      {s.exhausted && (
        <div
          className="banner error"
          title={s.exhausted.detail}
        >
          {t('stats.usage.exhausted', { reason: s.exhausted.reason })}
        </div>
      )}
      {!s.exhausted && s.balanceLevel === 'warn' && (
        <div className="banner warn">
          {t('stats.usage.lowBalance', { sum: formatAmount((s.minBalance ?? 0) * 2), caps: s.capsLabel })}
        </div>
      )}
      {s.balance && (
        <div className="limit-status">
          {s.balance.caps !== null ? (
            <span>
              {t('stats.usage.balance')}: <strong>{formatAmount(s.balance.caps)}</strong> {s.capsLabel}
              {s.minBalance ? <span className="muted small"> · {t('stats.usage.threshold', { sum: formatAmount(s.minBalance) })}</span> : null}
            </span>
          ) : (
            <span
              className="muted small"
              title={s.balance.error ?? ''}
            >
              {t('stats.usage.balanceFailed', { error: s.balance.error ?? '' })}
            </span>
          )}
        </div>
      )}
      <div className="usage-periods">
        {period(t('stats.usage.today'), s.today)}
        {period(t('stats.usage.week'), s.week)}
        {period(t('stats.usage.month30'), s.month)}
      </div>
      {s.month.requests === 0 ? (
        <p className="muted small">
          {t('stats.usage.noRelay')} <code>http://127.0.0.1:4317{s.relayPath}</code> {t('stats.usage.noRelayReadme')}
        </p>
      ) : (
        <>
          <BothubGroups
            title={t('stats.usage.projects30')}
            groups={s.byProject}
            s={s}
          />
          <BothubGroups
            title={t('stats.usage.models30')}
            groups={s.byModel}
            s={s}
          />
          <h3 className="usage-sub">{t('stats.usage.recent')}</h3>
          <table className="usage-table small">
            <tbody>
              {s.recent.slice(0, 8).map((r, i) => (
                <tr key={`${r.ts}:${i}`}>
                  <td
                    className="muted nowrap"
                    title={dateTime(r.ts)}
                  >
                    {relativeTime(r.ts)}
                  </td>
                  <td title={`${r.upstreamModel ?? ''}${r.stream ? t('stats.usage.stream') : ''}`}>{r.model ?? r.upstreamModel ?? '—'}</td>
                  <td
                    className={r.project ? '' : 'muted'}
                    title={ATTRIBUTION[r.attribution]}
                  >
                    {name(r.project)}
                  </td>
                  <td
                    className="num"
                    title={tokensTitle(r)}
                  >
                    {recordSpend(r, s)}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
      <p className="muted small">
        {t('stats.usage.capsNote', { label: s.costLabel })}
      </p>
    </section>
  );
}

function tokenTitle(tot: TokenTotals): string {
  return t('stats.usage.tokenTitle', { input: formatTokens(tot.inputTokens), read: formatTokens(tot.cacheReadTokens), write: formatTokens(tot.cacheCreationTokens), output: formatTokens(tot.outputTokens) });
}

function TokenGroups({ title, groups }: { title: string; groups: TokenGroup[] }) {
  if (!groups.length) return null;
  return (
    <>
      <h3 className="usage-sub">{title}</h3>
      <table className="usage-table small">
        <tbody>
          {groups.slice(0, 8).map((g) => (
            <tr key={g.key || '—'}>
              <td>{g.label}</td>
              <td className="num muted">{t('stats.usage.turns', { n: g.turns })}</td>
              <td
                className="num"
                title={tokenTitle(g)}
              >
                {formatTokens(g.totalTokens)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}

/** Карточка Cursor: токены за календарный месяц; полоса — только с квотой из конфига. */
export function CursorCard({ tick }: { tick: number }) {
  const { data: s, error } = useApi<CursorUsageSummary>('/api/cursor/usage', tick);
  if (error || !s) return null;
  const quota = s.monthlyTokens;
  const p = quota ? Math.round((s.month.totalTokens / quota) * 100) : null;
  const level = p === null ? '' : p >= 90 ? 'bad' : p >= 70 ? 'warn' : 'ok';
  const period = (label: string, tot: TokenTotals) => (
    <div className="usage-period">
      <span className="muted small">{label}</span>
      <strong title={tokenTitle(tot)}>{formatTokens(tot.totalTokens)}</strong>
      <span className="muted small">{t('stats.usage.turns', { n: tot.turns })}</span>
    </div>
  );
  return (
    <section className={`card limit-card usage-card ${level}`}>
      <h2 className="card-title">
        <span className={`source-dot ${level || 'ok'}`} />
        Cursor
        <span className="chip tiny muted">{s.modelPrefix}*</span>
        <span className="chip tiny">{t('stats.usage.tokens')}</span>
      </h2>
      {quota ? (
        <div className="limit-window">
          <div className="limit-row">
            <span>{t('stats.usage.monthOf', { used: formatTokens(s.month.totalTokens), quota: formatTokens(quota) })}</span>
            <strong>{p}%</strong>
          </div>
          <div className="limit-bar">
            <span
              className={`limit-fill ${level}`}
              style={{ width: `${Math.min(100, p ?? 0)}%` }}
            />
          </div>
          <div className="muted small">{t('stats.usage.resets', { date: dateTime(s.monthEnd) })}</div>
        </div>
      ) : null}
      <div className="usage-periods">
        {period(t('stats.usage.today'), s.today)}
        {period(t('stats.usage.week'), s.week)}
        {period(t('stats.usage.thisMonth'), s.month)}
      </div>
      {s.month.turns === 0 ? (
        <p className="muted small">{t('stats.usage.noTurns', { prefix: s.modelPrefix })}</p>
      ) : (
        <>
          <TokenGroups
            title={t('stats.usage.projectsMonth')}
            groups={s.byProject}
          />
          <TokenGroups
            title={t('stats.usage.modelsMonth')}
            groups={s.byModel}
          />
        </>
      )}
      <p className="muted small">
        {t('stats.usage.cursorNote')}{quota ? '' : t('stats.usage.cursorQuota')}.
      </p>
    </section>
  );
}
