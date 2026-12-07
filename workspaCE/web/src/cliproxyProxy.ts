// Свой прокси учётки CLIProxy: проверка формата (как на сервере, cliproxy_admin/proxy.rs),
// подпись чипа и текст результата «Проверить».

export const PROXY_SCHEMES = ['http://', 'https://', 'socks5://', 'socks5h://'];
export const PROXY_FORMAT_ERROR = 'Прокси — адрес http://, https://, socks5:// или socks5h:// с хостом, «direct» или пусто';

/** Ошибка формата или `null`. Пусто — общий прокси, `direct`/`none` — без прокси. */
export function proxyFormatError(raw: string): string | null {
  const s = raw.trim();
  if (!s || /^(direct|none)$/i.test(s)) return null;
  const lower = s.toLowerCase();
  if (!PROXY_SCHEMES.some((p) => lower.startsWith(p)) || /\s/.test(s)) return PROXY_FORMAT_ERROR;
  const rest = s.slice(s.indexOf('://') + 3);
  const authority = rest.split(/[/?#]/)[0];
  const host = authority.slice(authority.lastIndexOf('@') + 1);
  if (!host || host.startsWith(':')) return PROXY_FORMAT_ERROR;
  return null;
}

/** Подпись чипа у учётки: хост своего прокси, «без прокси» для direct, `null` — общий. */
export function proxyChip(a: { proxyUrl?: string | null; proxyHost?: string | null }): string | null {
  if (!a.proxyUrl) return null;
  if (a.proxyUrl === 'direct') return 'без прокси';
  return `прокси ${a.proxyHost ?? '?'}`;
}

export interface ProxyTest {
  ok: boolean;
  ms: number;
  status: number | null;
  target: string;
  via: string;
  error: string | null;
  shared?: boolean;
}

/** «работает · 120 мс» или текст ошибки; через какой прокси шли — в скобках. */
export function proxyTestText(r: ProxyTest): string {
  const via = r.via === 'direct' ? 'напрямую' : r.shared ? `общий ${r.via}` : r.via;
  return r.ok ? `работает · ${r.ms} мс (${via})` : `не работает: ${r.error ?? 'ошибка'} (${via})`;
}
