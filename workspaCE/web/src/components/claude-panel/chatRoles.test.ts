// Чей чат открыт и выбор сессии без React. `yarn test`.
import assert from 'node:assert/strict';
import type { BoardChats, ChatItem, SessionState, StoredSession } from '../../../../shared/types.ts';
import { boardPick, canContinue, chatRoles, clearTitle, curatorTail, endWho, endedSuccessor, headTitle, latestStored, plainPick, type RolesInput } from './chatRoles.ts';

const st = (id: string, o: Partial<SessionState> = {}): SessionState =>
  ({ id, sdkSessionId: `sdk-${id}`, projectId: 'p', taskKey: null, coordinator: false, title: '', status: 'idle', permissionMode: null, model: null, cwd: '/', costUsd: 0, createdAt: '', mcp: [], error: null, ...o }) as SessionState;
const board = (o: Partial<BoardChats['curator']> = {}, tasks: BoardChats['tasks'] = []): BoardChats => ({
  curator: { sessionId: 'cur', sdkSessionId: 'sdk-cur', model: null, inbox: 0, ...o },
  tasks,
});
const task = (id: string, o: Partial<BoardChats['tasks'][number]> = {}): BoardChats['tasks'][number] =>
  ({ id, number: 7, title: 'Починить', status: 'running', phaseStatus: null, sessionId: `t-${id}`, sdkSessionId: null, working: false, ...o }) as BoardChats['tasks'][number];
const base: RolesInput = { projectId: 'p', taskKey: null, taskLabel: null, boardChats: undefined, selected: null, viewSid: null, state: null, canGoCurator: false, sessionsLoaded: true };

// Куратор своей доски.
{
  const r = chatRoles({ ...base, boardChats: board(), selected: 'cur', viewSid: 'cur', state: st('cur') });
  assert.equal(r.boardMode, true);
  assert.equal(r.curatorChat, true);
  assert.equal(r.onCurator, true);
  assert.equal(r.boardTaskId, null);
  assert.equal(r.clearKind, 'curator');
  assert.equal(r.chatPlan, null, 'план куратора — AgentPlan taskId=null, не чат');
  assert.equal(r.curatorButton, false);
  assert.equal(endWho(r), 'curator');
  assert.equal(clearTitle(r, null), 'куратора проекта');
  assert.deepEqual(headTitle(r, 'Claude', null), { title: 'Куратор', sub: 'Claude · чат проекта' });
  // Лента ещё не пришла, но выбран живой куратор — это его чат.
  assert.equal(chatRoles({ ...base, boardChats: board(), selected: 'cur', viewSid: 'old', state: st('old') }).curatorChat, true);
  // Закрытый куратор и перезапуск на другой модели — по его разговору.
  assert.equal(chatRoles({ ...base, boardChats: board({ sessionId: null }), selected: 'dead', viewSid: 'dead', state: st('dead', { sdkSessionId: 'sdk-cur', status: 'closed' }) }).onCurator, true);
  assert.equal(chatRoles({ ...base, boardChats: board(), selected: 'new', viewSid: 'new', state: st('new', { rolledFrom: 'sdk-cur' }) }).onCurator, true);
}

// Проект со своей доской, открыт другой чат (старый разговор, координатор): не куратор, очистка — его.
{
  const r = chatRoles({ ...base, boardChats: board(), selected: 'old', viewSid: 'old', state: st('old') });
  assert.equal(r.curatorChat, false);
  assert.equal(r.onCurator, false);
  assert.equal(r.clearKind, 'plain');
  assert.equal(headTitle(r, 'Claude', null).title, 'Claude');
}

// Чат задачи доски внутри общего чата проекта (ссылка #N): подпись из списка чатов доски.
{
  const r = chatRoles({ ...base, boardChats: board({}, [task('42')]), selected: 't-42', viewSid: 't-42', state: st('t-42', { taskKey: 'board:42' }), canGoCurator: true });
  assert.equal(r.curatorChat, false);
  assert.equal(r.boardTaskId, '42');
  assert.equal(r.boardTaskHead, '#7 Починить');
  assert.equal(r.onCurator, false);
  assert.equal(r.planTaskId, '42');
  assert.equal(r.clearKind, 'task');
  assert.equal(r.needSlots, false);
  assert.equal(r.curatorButton, true);
  assert.equal(endWho(r), 'task');
  assert.equal(clearTitle(r, null), 'задачи #7 «Починить»');
  assert.deepEqual(headTitle(r, 'Claude', null), { title: 'Задача', sub: '#7 Починить · Claude' });
  // Задачи ещё нет в списке чатов — перечитать; подпись — от App или из заголовка сессии.
  const r2 = chatRoles({ ...base, boardChats: board(), selected: 't-9', viewSid: 't-9', state: st('t-9', { taskKey: 'board:9', title: 'Задача · Девять' }) });
  assert.equal(r2.needSlots, true);
  assert.equal(r2.boardTaskHead, 'Девять');
  assert.equal(chatRoles({ ...base, taskLabel: '#9 · Девять', boardChats: board(), selected: 't-9', viewSid: 't-9', state: st('t-9', { taskKey: 'board:9' }) }).boardTaskHead, '#9 · Девять');
}

// Страница задачи доски (`taskKey` = board:<id>): план агента задачи, «Куратор» есть.
{
  const r = chatRoles({ ...base, taskKey: 'board:5', canGoCurator: true, selected: 'x', viewSid: 'x', state: st('x', { taskKey: 'board:5' }) });
  assert.equal(r.boardMode, false);
  assert.equal(r.planTaskId, '5');
  assert.equal(r.boardTaskId, '5');
  assert.equal(r.curatorButton, true);
  assert.equal(r.chatPlan, null);
}

// Обычные чаты: задачи Redmine и общий.
{
  const r = chatRoles({ ...base, taskKey: '18862', taskLabel: '#18862 · Баг' });
  assert.equal(r.clearKind, 'plain');
  assert.equal(r.chatPlan, '18862');
  assert.equal(r.curatorButton, false, 'без своей доски кнопки нет');
  assert.equal(clearTitle(r, '#18862 · Баг'), '#18862 · Баг');
  assert.deepEqual(headTitle(r, 'Grok', '#18862 · Баг'), { title: 'Grok', sub: '#18862 · Баг' });
  const g = chatRoles({ ...base });
  assert.equal(g.clearKind, null);
  assert.equal(g.chatPlan, 'general');
  assert.equal(chatRoles({ ...base, sessionsLoaded: false }).chatPlan, null, 'ждём список чатов');
  assert.equal(clearTitle(g, null), 'этого чата');
  assert.equal(headTitle(g, 'Claude', null).sub, 'Общий чат');
  assert.equal(endWho(g), 'chat');
}

// Преемник закрытой сессии: живая с тем же разговором или начатая вместо него.
{
  const old = st('a', { status: 'closed', sdkSessionId: 'sdk-x' });
  assert.equal(endedSuccessor([st('b', { sdkSessionId: 'sdk-x' })], old, true, 'a')?.id, 'b');
  assert.equal(endedSuccessor([st('c', { sdkSessionId: 'sdk-y', rolledFrom: 'sdk-x' })], old, true, 'a')?.id, 'c');
  assert.equal(endedSuccessor([st('b', { sdkSessionId: 'sdk-x', status: 'closed' })], old, true, 'a'), undefined);
  assert.equal(endedSuccessor([st('b', { sdkSessionId: 'sdk-x' })], old, false, 'a'), undefined, 'живую не трогаем');
}

// Последний разговор и «Продолжить».
{
  const s = (id: string, at?: string) => ({ sdkSessionId: id, lastActiveAt: at }) as StoredSession;
  assert.equal(latestStored([s('a', '2026-01-01'), s('b', '2026-02-01'), s('c')])?.sdkSessionId, 'b');
  assert.equal(latestStored(undefined), undefined);
  const res = (recover: 'continue' | null): ChatItem => ({ kind: 'result', id: 'r', ts: '', costUsd: 0, durationMs: 0, turns: 1, isError: true, text: null, recover });
  assert.equal(canContinue(res('continue'), 'idle'), true);
  assert.equal(canContinue(res('continue'), 'running'), false);
  assert.equal(canContinue(res(null), 'idle'), false);
  assert.equal(canContinue(undefined, 'idle'), false);
}

// Выбор сессии своей доски.
{
  const b = board();
  assert.deepEqual(boardPick({ board: b, active: [], choice: undefined, remembered: undefined, curatorStartedHere: false }), { forget: false, to: 'cur' });
  assert.equal(boardPick({ board: b, active: [], choice: 'cur', remembered: 'cur', curatorStartedHere: false }), undefined, 'выбранный куратор известен');
  assert.equal(boardPick({ board: b, active: [], choice: null, remembered: undefined, curatorStartedHere: false }), undefined, 'новый чат — по просьбе');
  assert.equal(boardPick({ board: b, active: [st('zz')], choice: 'zz', remembered: 'zz', curatorStartedHere: false }), undefined, 'запомненная жива');
  assert.deepEqual(boardPick({ board: b, active: [], choice: 'gone', remembered: 'gone', curatorStartedHere: false }), { forget: true, to: 'cur' }, 'запомненная пропала');
  assert.equal(boardPick({ board: b, active: [], choice: 'gone', remembered: undefined, curatorStartedHere: false }), undefined, 'выбрана в этом окне — не трогаем');
  const sleeping = board({ sessionId: null });
  assert.deepEqual(boardPick({ board: sleeping, active: [], choice: undefined, remembered: undefined, curatorStartedHere: false }), { forget: false, to: 'revive' });
  assert.deepEqual(boardPick({ board: sleeping, active: [], choice: undefined, remembered: undefined, curatorStartedHere: true }), { forget: false, to: null }, 'поднимаем один раз');
  assert.deepEqual(boardPick({ board: board({ sessionId: null, sdkSessionId: null }), active: [], choice: undefined, remembered: undefined, curatorStartedHere: false }), { forget: false, to: null });
}

// Выбор сессии обычного чата.
{
  assert.deepEqual(plainPick({ active: [st('a'), st('b')], choice: undefined, remembered: undefined }), { forget: false, to: 'a' });
  assert.deepEqual(plainPick({ active: [], choice: undefined, remembered: undefined }), { forget: false, to: 'resume' });
  assert.equal(plainPick({ active: [st('a')], choice: 'a', remembered: 'a' }), undefined);
  assert.deepEqual(plainPick({ active: [st('b')], choice: 'a', remembered: 'a' }), { forget: true, to: 'b' }, 'запомненная закрыта');
  assert.deepEqual(plainPick({ active: [], choice: 'a', remembered: 'a' }), { forget: true, to: 'resume' });
  assert.equal(plainPick({ active: [], choice: 'a', remembered: undefined }), undefined, 'выбрана здесь — не трогаем');
  assert.equal(plainPick({ active: [], choice: null, remembered: undefined }), undefined);
  // Пустой чат стоял, потому что сессий не было (агент задачи между фазами): появилась — переходим.
  assert.deepEqual(plainPick({ active: [st('a')], choice: null, remembered: undefined, autoEmpty: true }), { forget: false, to: 'a' });
  assert.equal(plainPick({ active: [st('a')], choice: null, remembered: undefined }), undefined, '«Новая сессия» пользователя не трогаем');
}

console.log('chatRoles: ok');

// Чат куратора без живой ленты — хвост сохранённого разговора, а не пустой новый чат.
{
  const dead = board({ sessionId: null });
  // Перезапуск панели: процесса нет, подъём идёт или не начат.
  assert.equal(curatorTail({ board: dead, selected: null, feedReady: false, woken: null }), 'sdk-cur');
  // Подняли: снимка новой сессии ещё нет (список чатов о ней не знает) — хвост остаётся, без пустого кадра.
  assert.equal(curatorTail({ board: dead, selected: 'w', feedReady: false, woken: 'w' }), 'sdk-cur');
  assert.equal(curatorTail({ board: dead, selected: 'w', feedReady: true, woken: 'w' }), null);
  // Живой куратор, снимок в пути — тоже хвост; пришёл — живая лента.
  assert.equal(curatorTail({ board: board(), selected: 'cur', feedReady: false, woken: null }), 'sdk-cur');
  assert.equal(curatorTail({ board: board(), selected: 'cur', feedReady: true, woken: null }), null);
  // Чужой чат (задача, старый разговор), разговора у куратора нет, чат не доски — не трогаем.
  assert.equal(curatorTail({ board: board(), selected: 't-42', feedReady: false, woken: null }), null);
  assert.equal(curatorTail({ board: board({ sessionId: null, sdkSessionId: null }), selected: null, feedReady: false, woken: null }), null);
  assert.equal(curatorTail({ board: undefined, selected: null, feedReady: false, woken: null }), null);
}
