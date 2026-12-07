// Тесты чата задачи доски: `yarn test`.
import assert from 'node:assert/strict';
import { boardChatKey, boardOnlyTasks, chatEntryOf, curatorJump, headerChatAction, isDraftReply, isFinishedReply, showCuratorButton, taskLinkTarget, taskSessionUrl, withChatEntry } from './taskChat.ts';
import type { SessionState, StoredSession } from '../../shared/types.ts';

// Чат задачи доски без сессии (Backlog) открывается по ключу board:<id> — тому же, что у агента.
assert.equal(boardChatKey('c2f75ee4'), 'board:c2f75ee4');

// Адрес сессии задачи — один и тот же для карточки, страницы задачи и шапки.
assert.equal(taskSessionUrl('gearsmiths', '19f6aeb9'), '/api/p/gearsmiths/board/tasks/19f6aeb9/session');
assert.equal(taskSessionUrl('mega struct', 'a/b'), '/api/p/mega%20struct/board/tasks/a%2Fb/session');

// Открытая панель: нажатие иконки скрывает её — на любой странице.
assert.deepEqual(headerChatAction(true, 'work', 'abc'), { kind: 'hide' });
assert.deepEqual(headerChatAction(true, 'board', null), { kind: 'hide' });
assert.deepEqual(headerChatAction(true, 'settings', undefined), { kind: 'hide' });

// Страница задачи своей доски: открывается чат этой задачи, а не чат проекта.
assert.deepEqual(headerChatAction(false, 'work', 'abc'), { kind: 'task', taskId: 'abc' });

// Задача не выбрана или у неё нет своей доски — прежний чат проекта.
assert.deepEqual(headerChatAction(false, 'work', null), { kind: 'project' });
assert.deepEqual(headerChatAction(false, 'work', undefined), { kind: 'project' });

// Другие страницы — даже со следами ключа задачи — чат проекта (куратор).
assert.deepEqual(headerChatAction(false, 'board', 'abc'), { kind: 'project' });
assert.deepEqual(headerChatAction(false, 'repos', 'abc'), { kind: 'project' });
assert.deepEqual(headerChatAction(false, 'settings', 'abc'), { kind: 'project' });
assert.deepEqual(headerChatAction(false, 'tasks', 'abc'), { kind: 'project' });

// Ссылка «#12» из чата: нажатие открывает чат этой задачи, а не доску. Номер — из mdLinks.ts.
assert.deepEqual(taskLinkTarget('#/p/mega/board?task=12'), { project: 'mega', number: '12' });
assert.deepEqual(taskLinkTarget('#/p/mega%20struct/board?task=3'), { project: 'mega struct', number: '3' });
// Чужие ссылки и мусор — не чат задачи: доска без номера, страница задачи, пустота.
assert.equal(taskLinkTarget('#/p/mega/board'), null);
assert.equal(taskLinkTarget('#/p/mega/board?agent=x'), null);
assert.equal(taskLinkTarget('#/p/mega/t/19f6aeb9'), null);
assert.equal(taskLinkTarget('#/tasks/12'), null);
assert.equal(taskLinkTarget('#/p/mega/board?task=12&x=1'), null);
assert.equal(taskLinkTarget(undefined), null);

// Список «Задачи» проекта с Redmine: задачи доски без номера Redmine, в работе — первыми.
const bt = [
  { number: 2, title: 'Конфиг в БД', status: 'done' as const, redmine: null },
  { number: 3, title: 'Из Redmine', status: 'running' as const, redmine: 19059 },
  { number: 1, title: 'Отчёт по балансам', status: 'running' as const },
  { number: 4, title: 'Новая', status: 'backlog' as const, redmine: null },
];
assert.deepEqual(boardOnlyTasks(bt, '').map((t) => t.number), [1, 4, 2]);
assert.deepEqual(boardOnlyTasks(bt, 'баланс').map((t) => t.number), [1]);
assert.deepEqual(boardOnlyTasks(bt, '#2').map((t) => t.number), [2]);
assert.deepEqual(boardOnlyTasks(null, ''), []);

console.log('taskChat: ok');

// Задача в Done: сервер отдаёт прежний разговор (`stored`) вместо новой сессии — панель открывает читалку.
const stored: StoredSession = { sdkSessionId: 'b26c', projectId: 'slvs', taskKey: 'board:5703', title: 'Задача · x', createdAt: '', lastActiveAt: '' };
assert.equal(isFinishedReply({ stored, task: '5703', number: 17 }), true);
assert.equal(isFinishedReply({ id: 's1', status: 'idle' } as unknown as SessionState), false);

// Задача в Backlog без разговора: черновик — пустой чат задачи, без запуска агента.
assert.equal(isDraftReply({ draft: true, task: 'a1', number: 4, title: 'x' }), true);
assert.equal(isDraftReply({ id: 's1', status: 'idle' } as unknown as SessionState), false);
assert.equal(isDraftReply({ stored, task: '5703', number: 17 }), false);

// «К куратору» из чата задачи: «назад» по истории возвращает ровно в тот чат задачи и ту сессию.
const fromTask = { project: 'slvs', page: true, key: null, session: '0b2ed003', label: '#26 · Один чат' };
const jump = curatorJump(fromTask, 'cur-1');
assert.deepEqual(jump.back, fromTask);
assert.deepEqual(jump.to, { project: 'slvs', page: false, key: null, session: 'cur-1' }, 'куратор — чат проекта поверх страницы, его живая сессия');
const st = withChatEntry({ desk: { depth: 2, chat: true } }, jump.back);
assert.deepEqual(chatEntryOf(st), fromTask);
assert.deepEqual((st as { desk: unknown }).desk, { depth: 2, chat: true }, 'глубина панели на телефоне не теряется');
assert.equal(chatEntryOf(null), null);
assert.equal(chatEntryOf({ desk: { depth: 1 } }), null);
assert.equal(chatEntryOf({ slvsChat: { page: true } }), null, 'без проекта — не наша запись');
assert.deepEqual(chatEntryOf(withChatEntry(null, { project: 'p', page: false, key: 'board:x', session: null })), { project: 'p', page: false, key: 'board:x', session: null, label: null });

// Кнопка «Куратор»: только в чате задачи проекта со своей доской; у самого куратора её нет.
assert.equal(showCuratorButton({ board: true, onCurator: false, taskChat: true }), true);
assert.equal(showCuratorButton({ board: true, onCurator: true, taskChat: false }), false);
assert.equal(showCuratorButton({ board: false, onCurator: false, taskChat: true }), false, 'без своей доски куратора нет');
assert.equal(showCuratorButton({ board: true, onCurator: false, taskChat: false }), false);
console.log('taskChat (черновик, куратор): ok');
