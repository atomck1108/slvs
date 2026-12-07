// Ссылки в чатах: `yarn test`.
import assert from 'node:assert/strict';
import { classifyHref, fileUrl, handleLinkClick, linkAction, linkUsable, tauriInvoke } from './links.ts';

// Разбор адресов.
assert.deepEqual(classifyHref('#/p/mega/board?task=12'), { kind: 'internal' });
assert.deepEqual(classifyHref('https://example.com/a?b=1'), { kind: 'external', url: 'https://example.com/a?b=1' });
assert.deepEqual(classifyHref('HTTP://x.org'), { kind: 'external', url: 'HTTP://x.org' });
assert.deepEqual(classifyHref('mailto:a@b.c'), { kind: 'external', url: 'mailto:a@b.c' });
assert.deepEqual(classifyHref('obsidian://open?vault=v'), { kind: 'external', url: 'obsidian://open?vault=v' });
assert.deepEqual(classifyHref('//cdn.x/y'), { kind: 'external', url: 'https://cdn.x/y' });
assert.deepEqual(classifyHref('/api/claude/uploads/mega/a.png'), { kind: 'resource', url: '/api/claude/uploads/mega/a.png' });
assert.deepEqual(classifyHref('file:///home/u/%D0%BE%D1%82%D1%87%D1%91%D1%82.md'), { kind: 'local', url: '/home/u/отчёт.md' });
assert.deepEqual(classifyHref('file://evil.host/share/x'), { kind: 'none' });
assert.deepEqual(classifyHref('/home/u/proj/src/main.rs'), { kind: 'local', url: '/home/u/proj/src/main.rs' });
assert.deepEqual(classifyHref('~/notes/a.md'), { kind: 'local', url: '~/notes/a.md' });
assert.deepEqual(classifyHref('C:\\Users\\u\\a.txt'), { kind: 'local', url: 'C:\\Users\\u\\a.txt' });
assert.deepEqual(classifyHref('javascript:alert(1)'), { kind: 'none' });
assert.deepEqual(classifyHref('data:text/html,x'), { kind: 'none' });
assert.deepEqual(classifyHref('src/main.rs'), { kind: 'none' }, 'относительный путь — неизвестно от какой папки');
assert.deepEqual(classifyHref(''), { kind: 'none' });

// Окно Tauri: внешнее и файлы — командой окна; браузер: новая вкладка, файлов нет.
assert.deepEqual(linkAction('https://example.com', true), { do: 'open', url: 'https://example.com' });
assert.deepEqual(linkAction('https://example.com', false), { do: 'default', newTab: true });
assert.deepEqual(linkAction('#/limits', true), { do: 'default' });
assert.deepEqual(linkAction('/api/redmine/attachments/5', true), { do: 'default', newTab: true });
assert.deepEqual(linkAction('/home/u/a b.png', true), { do: 'open', url: 'file:///home/u/a%20b.png' });
assert.deepEqual(linkAction('/home/u/a.png', false), { do: 'block' }, 'на телефоне пути ПК — текст');
assert.deepEqual(linkAction('~/a.png', true), { do: 'block' });
assert.deepEqual(linkAction('javascript:alert(1)', true), { do: 'block' });
assert.equal(linkUsable('/home/u/a.png', false), false);
assert.equal(linkUsable('/home/u/a.png', true), true);
assert.equal(linkUsable('https://x', false), true);
assert.equal(fileUrl('/tmp/отчёт #1.md'), 'file:///tmp/%D0%BE%D1%82%D1%87%D1%91%D1%82%20%231.md');

// Команда окна видна только в Tauri.
assert.equal(tauriInvoke({}), null);
assert.equal(typeof tauriInvoke({ __TAURI_INTERNALS__: { invoke: async () => null } }), 'function');

// Обработчик щелчка: подделка ссылки и события без DOM.
function anchor(href: string, extra: Record<string, string> = {}) {
  const attrs: Record<string, string> = { href, ...extra };
  const a = {
    target: '',
    rel: '',
    getAttribute: (k: string) => attrs[k] ?? null,
    hasAttribute: (k: string) => k in attrs,
    closest: () => a,
  };
  return a;
}
function click(a: ReturnType<typeof anchor>, button = 0) {
  const ev = { button, defaultPrevented: false, target: a, preventDefault() { this.defaultPrevented = true; } };
  return ev;
}
const calls: [string, unknown][] = [];
const invoke = async (cmd: string, args?: Record<string, unknown>) => {
  calls.push([cmd, args]);
  return null;
};
const tabs: string[] = [];

// Tauri: внешняя ссылка — в системный браузер, окно никуда не уходит.
let a = anchor('https://github.com/x/y/pull/1');
let ev = click(a);
handleLinkClick(ev as unknown as MouseEvent, invoke, (u) => tabs.push(u));
assert.equal(ev.defaultPrevented, true);
assert.deepEqual(calls.pop(), ['open_external', { url: 'https://github.com/x/y/pull/1' }]);

// Tauri: маршрут панели — как обычно.
a = anchor('#/p/mega/board?task=3');
ev = click(a);
handleLinkClick(ev as unknown as MouseEvent, invoke);
assert.equal(ev.defaultPrevented, false);
assert.equal(calls.length, 0);

// Браузер (телефон): новая вкладка с noopener.
a = anchor('https://example.com');
ev = click(a);
handleLinkClick(ev as unknown as MouseEvent, null);
assert.equal(ev.defaultPrevented, false);
assert.equal(a.target, '_blank');
assert.equal(a.rel, 'noopener noreferrer');

// Браузер: путь ПК не уводит страницу в 404.
a = anchor('/home/u/x.log');
ev = click(a);
handleLinkClick(ev as unknown as MouseEvent, null);
assert.equal(ev.defaultPrevented, true);

// Средняя кнопка и скачивание — не трогаем.
ev = click(anchor('https://example.com'), 1);
handleLinkClick(ev as unknown as MouseEvent, invoke);
assert.equal(ev.defaultPrevented, false);
ev = click(anchor('/api/x', { download: 'x' }));
handleLinkClick(ev as unknown as MouseEvent, invoke);
assert.equal(ev.defaultPrevented, false);

// Команда окна не сработала — внешняя ссылка всё равно открывается вкладкой.
const failing = async () => {
  throw new Error('нет команды');
};
ev = click(anchor('https://example.org'));
handleLinkClick(ev as unknown as MouseEvent, failing, (u) => tabs.push(u));
await new Promise((r) => setTimeout(r, 0));
assert.deepEqual(tabs, ['https://example.org']);

console.log('links: ok');
