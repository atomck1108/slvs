// Тесты записей истории панели (переходы назад в полном экране): `yarn test`.
import assert from 'node:assert/strict';
import { chatBaseOf, chatNavState, depthOf, isChatEntry, isInstalledDisplay, navState, needsFloor, pageNavState, popAction, sameChat, stepsToPage } from './navHistory.ts';
import { chatEntryOf, withChatEntry, type ChatEntry } from './taskChat.ts';

// Глубина — только неотрицательное целое; пустая и битая запись — первая.
assert.equal(depthOf({ desk: { depth: 3 } }), 3);
assert.equal(depthOf({ desk: { depth: 0 } }), 0);
assert.equal(depthOf({ desk: { depth: -2 } }), 0);
assert.equal(depthOf({ desk: { depth: 2.7 } }), 2);
assert.equal(depthOf({ desk: { depth: '4' } }), 0);
assert.equal(depthOf({ desk: { depth: NaN } }), 0);
assert.equal(depthOf(null), 0);

// Отметка чата: снимается только своя запись.
assert.equal(isChatEntry({ desk: { depth: 2, chat: true } }), true);
assert.equal(isChatEntry({ desk: { depth: 2 } }), false);
assert.equal(isChatEntry({ desk: { depth: 2, chat: 'yes' } }), false);
assert.equal(isChatEntry(null), false);

// Чужие поля записи сохраняются (их кладут Approvals и remote.ts), desk заменяется целиком.
assert.deepEqual(navState({ foo: 1, desk: { depth: 9 } }, { depth: 4 }), { foo: 1, desk: { depth: 4 } });
assert.deepEqual(navState(null, { depth: 1, chat: true }), { desk: { depth: 1, chat: true } });
assert.deepEqual(navState('x', { depth: 0 }), { desk: { depth: 0 } });

// Приложение без браузерных кнопок: полный экран или установленное (standalone).
const modes = (...on: string[]) => (q: string) => on.some((m) => q === `(display-mode: ${m})`);
assert.equal(isInstalledDisplay(modes('fullscreen')), true);
assert.equal(isInstalledDisplay(modes('standalone')), true);
assert.equal(isInstalledDisplay(modes('browser')), false);

// Упор истории: только установленному приложению и только когда ниже записей панели нет.
assert.equal(needsFloor({ desk: { depth: 0 } }, true), true);
assert.equal(needsFloor({ desk: { depth: 0, chat: true } }, true), true);
assert.equal(needsFloor(undefined, true), true);
assert.equal(needsFloor({ desk: { depth: 1 } }, true), false);
assert.equal(needsFloor({ desk: { depth: 3, chat: true } }, true), false);
assert.equal(needsFloor({ desk: { depth: 0 } }, false), false);
assert.equal(needsFloor({ desk: { depth: 0, chat: true } }, false), false);

// Чаты на телефоне: каждое переключение — своя запись, «назад» — прежний чат или страница.
const curator: ChatEntry = { project: 'p', page: false, key: null, session: 'cur', label: null };
const t57: ChatEntry = { project: 'p', page: false, key: 'board:57', session: 's57', label: '#57' };
const t12: ChatEntry = { project: 'p', page: false, key: 'board:12', session: null, label: '#12' };

// Запись страницы не несёт чата: копия записи (упор, ссылка) не откроет старый чат «назад».
const stale = withChatEntry({ desk: { depth: 2, chat: true, base: 1 }, foo: 1 }, t57);
assert.deepEqual(pageNavState(stale, 0), { foo: 1, desk: { depth: 0 } });
assert.equal(chatEntryOf(pageNavState(stale, 3)), null);
assert.equal(isChatEntry(pageNavState(stale, 3)), false);
assert.deepEqual(pageNavState(null, 1), { desk: { depth: 1 } });

// Стопка чатов: страница (1) → куратор (2) → #57 (3) → #12 (4); основание у всех — страница.
const page1 = pageNavState(null, 1);
const c2 = chatNavState(page1, curator);
const c3 = chatNavState(c2, t57);
const c4 = chatNavState(c3, t12);
assert.deepEqual(c2, { desk: { depth: 2, chat: true, base: 1 }, slvsChat: curator });
assert.deepEqual(c3.desk, { depth: 3, chat: true, base: 1 });
assert.deepEqual(chatEntryOf(c3), t57);
assert.deepEqual(chatEntryOf(c4), t12);
assert.equal(chatBaseOf(c4), 1);
assert.equal(chatBaseOf(page1), 1);
// Без описания (чат открыт не переключением) — запись чата без slvsChat, чужое описание не копируется.
assert.deepEqual(chatNavState(c3, null), { desk: { depth: 4, chat: true, base: 1 } });
// Закрыть чат совсем: снять всю стопку до страницы.
assert.equal(stepsToPage(c2), 1);
assert.equal(stepsToPage(c4), 3);
assert.equal(stepsToPage(page1), 0);
// Битое основание: чат хотя бы на шаг выше страницы.
assert.equal(chatBaseOf({ desk: { depth: 3, chat: true, base: 7 } }), 2);
assert.equal(chatBaseOf({ desk: { depth: 3, chat: true } }), 2);
assert.equal(stepsToPage({ desk: { depth: 3, chat: true, base: -1 } }), 1);

// «Назад»: запись чата — открыть её чат, запись страницы — закрыть чат, чужая — отдать hashchange.
assert.deepEqual(popAction(c3, true), { kind: 'chat', depth: 3, entry: t57 });
assert.deepEqual(popAction(c2, false), { kind: 'chat', depth: 2, entry: curator });
assert.deepEqual(popAction({ desk: { depth: 2, chat: true } }, true), { kind: 'chat', depth: 2, entry: null });
assert.deepEqual(popAction(page1, true), { kind: 'page', depth: 1, floor: false });
assert.deepEqual(popAction(pageNavState(null, 0), true), { kind: 'page', depth: 0, floor: true });
assert.deepEqual(popAction(pageNavState(null, 0), false), { kind: 'page', depth: 0, floor: false });
assert.deepEqual(popAction(null, true), { kind: 'foreign' });
assert.deepEqual(popAction({ slvsChat: t57 }, true), { kind: 'foreign' });

// Повторные «назад» по стопке всегда идут вниз и доходят до страницы: глубина убывает на каждом шаге.
const stack = [pageNavState(null, 0), page1, c2, c3, c4];
for (let i = stack.length - 1; i > 0; i--) {
  const a = popAction(stack[i - 1], true);
  assert.ok(a.kind !== 'foreign' && a.depth < depthOf(stack[i]));
  if (a.kind === 'chat') assert.equal(sameChat(a.entry, chatEntryOf(stack[i])), false, 'назад не открывает тот же чат');
}

// Тот же чат повторно — без новой записи; другая сессия или ключ — другой чат.
assert.equal(sameChat(t57, { ...t57, label: 'другая подпись' }), true);
assert.equal(sameChat(t57, { ...t57, session: null }), false);
assert.equal(sameChat(t57, t12), false);
assert.equal(sameChat(curator, { ...curator, project: 'q' }), false);
assert.equal(sameChat(null, t57), false);

console.log('navHistory: ok');
