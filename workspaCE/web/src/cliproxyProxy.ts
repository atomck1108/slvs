// Свой прокси учётки CLIProxy: проверка формата (как на сервере, cliproxy_admin/proxy.rs),
// подпись чипа и текст результата «Проверить».

import { t } from './i18n/index.ts';

export const PROXY_SCHEMES = ['http://', 'https://', 'socks5://', 'socks5h://'];
/** Текст ошибки формата — на языке панели (функция, чтобы не застывал при импорте). */
export const proxyFormatErrorText = () => t('integrations.proxy.formatError');

/** Ошибка формата или `null`. Пусто — общий прокси, `direct`/`none` — без прокси. */
export function proxyFormatError(raw: string): string | null {
  const s = raw.trim();
  if (!s || /^(direct|none)$/i.test(s)) return null;
  const lower = s.toLowerCase();
  if (!PROXY_SCHEMES.some((p) => lower.startsWith(p)) || /\s/.test(s)) return proxyFormatErrorText();
  const rest = s.slice(s.indexOf('://') + 3);
  const authority = rest.split(/[/?#]/)[0];
  const host = authority.slice(authority.lastIndexOf('@') + 1);
  if (!host || host.startsWith(':')) return proxyFormatErrorText();
  return null;
}

/** Подпись чипа у учётки: хост своего прокси, «без прокси» для direct, `null` — общий. */
export function proxyChip(a: { proxyUrl?: string | null; proxyHost?: string | null }): string | null {
  if (!a.proxyUrl) return null;
  if (a.proxyUrl === 'direct') return t('integrations.proxy.chipDirect');
  return t('integrations.proxy.chip', { host: a.proxyHost ?? '?' });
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
  const via = r.via === 'direct' ? t('integrations.proxy.viaDirect') : r.shared ? t('integrations.proxy.viaShared', { via: r.via }) : r.via;
  return r.ok ? t('integrations.proxy.works', { ms: r.ms, via }) : t('integrations.proxy.fails', { error: r.error ?? t('common.error').toLowerCase(), via });
}
