import type { WebSearchStatus } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { relativeTime } from '../format.ts';

const KEYS: { id: keyof WebSearchStatus['keys']; label: string; env: string; url: string }[] = [
  { id: 'brave', label: 'Brave Search', env: 'BRAVE_API_KEY', url: 'https://api-dashboard.search.brave.com' },
  { id: 'tavily', label: 'Tavily', env: 'TAVILY_API_KEY', url: 'https://app.tavily.com' },
  { id: 'exa', label: 'Exa', env: 'EXA_API_KEY', url: 'https://dashboard.exa.ai/api-keys' },
  { id: 'searxng', label: 'SearXNG', env: 'SEARXNG_URL', url: '' },
];

/** Короткая подпись: «Поиск: DuckDuckGo», «Поиск: Brave (ключ есть)», «Поиск: не настроен». */
export function webSearchLabel(s: WebSearchStatus): string {
  if (!s.enabled || !s.provider) return 'Поиск: не настроен';
  return `Поиск: ${s.label}${s.keyed && s.provider !== 'searxng' ? ' (ключ есть)' : ''}`;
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
        Поиск в интернете
        <span className={`chip tiny ${level}`}>{webSearchLabel(s)}</span>
      </h2>
      <p className="muted small">
        MCP «web» у всех сессий (чаты, куратор, агенты задач) и любой модели: <code>web_search</code> и <code>fetch_url</code> без карточки
        разрешения.
        {s.builtinDisabledForNonAnthropic ? ' Встроенный WebSearch у моделей не из подписки Claude выключен.' : ''}
      </p>
      {s.note && <div className="banner warn small">{s.note}</div>}
      {s.last && (
        <p className="small">
          Последний поиск {relativeTime(s.last.at)}: {s.last.ok ? 'успешно' : <span className="warn-text">ошибка — {s.last.error}</span>}
        </p>
      )}
      <dl className="kv small">
        {KEYS.map((k) => (
          <div key={k.id} style={{ display: 'contents' }}>
            <dt>{k.label}</dt>
            <dd>{s.keys[k.id] ? 'есть' : '—'}</dd>
          </div>
        ))}
      </dl>
      {!s.keyed && (
        <p className="muted small">
          Без ключа ищет DuckDuckGo: бесплатно, но он может попросить капчу. Надёжнее с ключом: получите его ({KEYS.filter((k) => k.url).map((k, n) => (
            <span key={k.id}>
              {n ? ', ' : ''}
              <a href={k.url} target="_blank" rel="noreferrer">{k.label}</a>
            </span>
          ))}) и впишите в <code>{s.envFile}</code>, например <code>BRAVE_API_KEY=…</code>. Перезапуск не нужен.
        </p>
      )}
      <p className="muted small">
        Провайдер: <code>web.search.provider</code> = <code>{s.configured}</code> в desk.config.json (auto — первый ключ из файла).
      </p>
    </section>
  );
}
