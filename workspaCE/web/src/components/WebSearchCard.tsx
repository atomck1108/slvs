import type { WebSearchStatus } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { relativeTime } from '../format.ts';
import { t } from '../i18n/index.ts';

const KEYS: { id: keyof WebSearchStatus['keys']; label: string; env: string; url: string }[] = [
  { id: 'brave', label: 'Brave Search', env: 'BRAVE_API_KEY', url: 'https://api-dashboard.search.brave.com' },
  { id: 'tavily', label: 'Tavily', env: 'TAVILY_API_KEY', url: 'https://app.tavily.com' },
  { id: 'exa', label: 'Exa', env: 'EXA_API_KEY', url: 'https://dashboard.exa.ai/api-keys' },
  { id: 'searxng', label: 'SearXNG', env: 'SEARXNG_URL', url: '' },
];

/** Короткая подпись: «Поиск: DuckDuckGo», «Поиск: Brave (ключ есть)», «Поиск: не настроен». */
export function webSearchLabel(s: WebSearchStatus): string {
  if (!s.enabled || !s.provider) return t('integrations.webSearch.notConfigured');
  return t(s.keyed && s.provider !== 'searxng' ? 'integrations.webSearch.labelKeyed' : 'integrations.webSearch.label', { label: s.label });
}

/** Карточка «Поиск в интернете» на странице «Лимиты»: MCP «web» для всех сессий и моделей. */
export function WebSearchCard({ tick }: { tick: number }) {
  const { data: s, error } = useApi<WebSearchStatus>('/api/web/status', tick);
  // Electron/TS-сервер этого маршрута не знает.
  if (error || !s) return null;
  const failed = s.last && !s.last.ok;
  const level = !s.enabled || !s.provider ? 'bad' : failed ? 'warn' : s.keyed ? 'ok' : 'warn';
  return (
    <section className={`card limit-card usage-card ${level}`}>
      <h2 className="card-title">
        <span className={`source-dot ${level}`} />
        {t('integrations.webSearch.title')}
        <span className={`chip tiny ${level}`}>{webSearchLabel(s)}</span>
      </h2>
      <p className="muted small">
        {t('integrations.webSearch.intro1')} <code>web_search</code> {t('integrations.webSearch.and')} <code>fetch_url</code> {t('integrations.webSearch.intro2')}
        {s.builtinDisabledForNonAnthropic ? ` ${t('integrations.webSearch.builtinOff')}` : ''}
      </p>
      {s.note && <div className="banner warn small">{s.note}</div>}
      {s.last && (
        <p className="small">
          {t('integrations.webSearch.last', { when: relativeTime(s.last.at) })} {s.last.ok ? t('integrations.webSearch.success') : <span className="warn-text">{t('integrations.webSearch.failed', { error: s.last.error ?? '' })}</span>}
        </p>
      )}
      <dl className="kv small">
        {KEYS.map((k) => (
          <div key={k.id} style={{ display: 'contents' }}>
            <dt>{k.label}</dt>
            <dd>{s.keys[k.id] ? t('integrations.webSearch.present') : '—'}</dd>
          </div>
        ))}
      </dl>
      {!s.keyed && (
        <p className="muted small">
          {t('integrations.webSearch.noKey1')} ({KEYS.filter((k) => k.url).map((k, n) => (
            <span key={k.id}>
              {n ? ', ' : ''}
              <a href={k.url} target="_blank" rel="noreferrer">{k.label}</a>
            </span>
          ))}) {t('integrations.webSearch.noKey2')} <code>{s.envFile}</code>{t('integrations.webSearch.noKey3')} <code>BRAVE_API_KEY=…</code>{t('integrations.webSearch.noKey4')}
        </p>
      )}
      <p className="muted small">
        {t('integrations.webSearch.provider')} <code>web.search.provider</code> = <code>{s.configured}</code> {t('integrations.webSearch.providerNote')}
      </p>
    </section>
  );
}
