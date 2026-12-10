import assert from 'node:assert/strict';
import { proxyFormatErrorText, proxyChip, proxyFormatError, proxyTestText } from './cliproxyProxy.ts';

// Формат — как у CLIProxy: пусто, direct, http(s)/socks5(h) с хостом.
for (const ok of ['', '  ', 'direct', 'DIRECT', 'none', 'http://h:3128', 'https://u:p@h', 'socks5://1.2.3.4:1080', 'socks5h://user:pa%40ss@proxy.example:1080', 'socks5://u:***@h:1080'])
  assert.equal(proxyFormatError(ok), null, ok);
for (const bad of ['ftp://h', 'h:3128', 'socks4://h', 'http://', 'http://u:p@', 'http://h :1', 'мусор', 'http://:3128'])
  assert.equal(proxyFormatError(bad), proxyFormatErrorText(), bad);

// Чип: только хост, без логина и пароля; direct — «без прокси»; общий — нет чипа.
assert.equal(proxyChip({ proxyUrl: 'socks5://u:***@h:1080', proxyHost: 'h:1080' }), 'прокси h:1080');
assert.equal(proxyChip({ proxyUrl: 'direct', proxyHost: null }), 'без прокси');
assert.equal(proxyChip({ proxyUrl: null }), null);

// Результат «Проверить».
const base = { status: 200, target: 'https://api.anthropic.com/', error: null };
assert.equal(proxyTestText({ ...base, ok: true, ms: 182, via: 'socks5://u:***@h:1080' }), 'работает · 182 мс (socks5://u:***@h:1080)');
assert.equal(proxyTestText({ ...base, ok: true, ms: 40, via: 'direct' }), 'работает · 40 мс (напрямую)');
assert.equal(proxyTestText({ ...base, ok: true, ms: 40, via: 'http://g:3128', shared: true }), 'работает · 40 мс (общий http://g:3128)');
assert.equal(proxyTestText({ ...base, ok: false, ms: 3, status: null, via: 'http://h:1', error: 'connection refused' }), 'не работает: connection refused (http://h:1)');
console.log('cliproxyProxy: ok');
