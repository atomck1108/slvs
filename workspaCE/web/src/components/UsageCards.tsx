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
import { dateTime, formatAmount, formatBothubSpend, formatTokens, plural, relativeTime } from '../format.ts';

const ATTRIBUTION: Record<BothubUsageRecord['attribution'], string> = {
  header: 'по id сессии Claude Code',
  single: 'единственная сессия BotHub в работе',
  project: 'только проект: работало несколько сессий',
  none: 'не определено',
};

function tokensTitle(t: { promptTokens?: number; completionTokens?: number }): string {
  return `вход ${formatTokens(t.promptTokens ?? 0)}, выход ${formatTokens(t.completionTokens ?? 0)} токенов`;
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
  const name = (id?: string) => (id ? (projects.find((p) => p.id === id)?.name ?? id) : 'не определено');
  const period = (label: string, t: BothubTotals) => (
    <div className="usage-period">
      <span className="muted small">{label}</span>
      <strong title={tokensTitle(t)}>{formatBothubSpend(t, s)}</strong>
      <span className="muted small">{plural(t.requests, 'запрос', 'запроса', 'запросов')}</span>
    </div>
  );
  return (
    <section className="card limit-card usage-card">
      <h2 className="card-title">
        <span className="source-dot ok" />
        BotHub
        <span className="chip tiny muted">{s.modelPrefix}*</span>
        <span className="chip tiny">по факту</span>
      </h2>
      {s.exhausted && (
        <div
          className="banner error"
          title={s.exhausted.detail}
        >
          BotHub: {s.exhausted.reason}. Модели BotHub недоступны: маршрутизатор и запасные модели их не берут, пока
          удачный запрос или баланс выше порога не снимут отметку.
        </div>
      )}
      {!s.exhausted && s.balanceLevel === 'warn' && (
        <div className="banner warn">
          Баланс BotHub ниже двойного порога ({formatAmount((s.minBalance ?? 0) * 2)} {s.capsLabel}): скоро модели BotHub
          будут отключены.
        </div>
      )}
      {s.balance && (
        <div className="limit-status">
          {s.balance.caps !== null ? (
            <span>
              Баланс: <strong>{formatAmount(s.balance.caps)}</strong> {s.capsLabel}
              {s.minBalance ? <span className="muted small"> · порог {formatAmount(s.minBalance)}</span> : null}
            </span>
          ) : (
            <span
              className="muted small"
              title={s.balance.error ?? ''}
            >
              Баланс не получен: {s.balance.error}
            </span>
          )}
        </div>
      )}
      <div className="usage-periods">
        {period('Сегодня', s.today)}
        {period('7 дней', s.week)}
        {period('30 дней', s.month)}
      </div>
      {s.month.requests === 0 ? (
        <p className="muted small">
          Запросов через прослойку ещё не было. CLIProxy должен ходить в BotHub через <code>http://127.0.0.1:4317{s.relayPath}</code> (см. README, «Расход BotHub и Cursor»).
        </p>
      ) : (
        <>
          <BothubGroups
            title="Проекты, 30 дней"
            groups={s.byProject}
            s={s}
          />
          <BothubGroups
            title="Модели, 30 дней"
            groups={s.byModel}
            s={s}
          />
          <h3 className="usage-sub">Последние запросы</h3>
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
                  <td title={`${r.upstreamModel ?? ''}${r.stream ? ' · поток' : ''}`}>{r.model ?? r.upstreamModel ?? '—'}</td>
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
        Капсы — внутренняя валюта BotHub (usage.bothub.caps). «{s.costLabel}» — поле usage.cost: в документации BotHub единица не указана.
      </p>
    </section>
  );
}

function tokenTitle(t: TokenTotals): string {
  return `вход ${formatTokens(t.inputTokens)}, кэш: чтение ${formatTokens(t.cacheReadTokens)}, запись ${formatTokens(t.cacheCreationTokens)}, выход ${formatTokens(t.outputTokens)}`;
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
              <td className="num muted">{plural(g.turns, 'ход', 'хода', 'ходов')}</td>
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
  const period = (label: string, t: TokenTotals) => (
    <div className="usage-period">
      <span className="muted small">{label}</span>
      <strong title={tokenTitle(t)}>{formatTokens(t.totalTokens)}</strong>
      <span className="muted small">{plural(t.turns, 'ход', 'хода', 'ходов')}</span>
    </div>
  );
  return (
    <section className={`card limit-card usage-card ${level}`}>
      <h2 className="card-title">
        <span className={`source-dot ${level || 'ok'}`} />
        Cursor
        <span className="chip tiny muted">{s.modelPrefix}*</span>
        <span className="chip tiny">токены</span>
      </h2>
      {quota ? (
        <div className="limit-window">
          <div className="limit-row">
            <span>Месяц: {formatTokens(s.month.totalTokens)} из {formatTokens(quota)}</span>
            <strong>{p}%</strong>
          </div>
          <div className="limit-bar">
            <span
              className={`limit-fill ${level}`}
              style={{ width: `${Math.min(100, p ?? 0)}%` }}
            />
          </div>
          <div className="muted small">сброс {dateTime(s.monthEnd)}</div>
        </div>
      ) : null}
      <div className="usage-periods">
        {period('Сегодня', s.today)}
        {period('7 дней', s.week)}
        {period('Этот месяц', s.month)}
      </div>
      {s.month.turns === 0 ? (
        <p className="muted small">В этом месяце ходов моделей {s.modelPrefix}* ещё не было.</p>
      ) : (
        <>
          <TokenGroups
            title="Проекты, месяц"
            groups={s.byProject}
          />
          <TokenGroups
            title="Модели, месяц"
            groups={s.byModel}
          />
        </>
      )}
      <p className="muted small">
        Токены, которые сообщил Claude Code за каждый ход: вход, кэш и выход. Цен Cursor не отдаёт{quota ? '' : '; квоту можно задать в cursor.monthlyTokens'}.
      </p>
    </section>
  );
}
