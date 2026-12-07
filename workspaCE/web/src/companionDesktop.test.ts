// Компаньон на рабочем столе: пересылка реплик панели в окно, «окно открыто», форма ввода окна,
// ответ мини-чата → реплика аватара, разрешения команд окна (Tauri).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { companion, type CompanionCommand } from './companion/bus.ts';
import {
  applyMsg,
  desktopOpen,
  HELLO_TTL,
  hitRects,
  isDesktopPage,
  keyboardLift,
  lastModel,
  nextHello,
  pad,
  PANEL_CHAT_KEY,
  readChatOpen,
  relayable,
  replyCue,
  sameRects,
  saveChatOpen,
  startRelay,
  type DesktopMsg,
} from './companion/desktop.ts';
import { parseCues } from './companion/tags.ts';

const here = dirname(fileURLToPath(import.meta.url));

// --- страница окна ---
{
  assert.equal(isDesktopPage('?companion=desktop'), true);
  assert.equal(isDesktopPage('?companion=panel'), false);
}

// --- что пересылается окну ---
{
  assert.deepEqual(relayable({ type: 'cue', cue: { emotion: 'happy', say: 'Мур', sayId: 'a:0' } }), { type: 'cue', cue: { emotion: 'happy', say: 'Мур', sayId: 'a:0' } });
  assert.equal(relayable({ type: 'cue', cue: { say: 'Щекотно', sayId: 'touch:1' } }), null, 'касания панели окну не нужны');
  assert.deepEqual(relayable({ type: 'busy', busy: true }), { type: 'busy', busy: true });
  assert.deepEqual(relayable({ type: 'stop-speaking' }), { type: 'stop' });
  assert.equal(relayable({ type: 'speak', input: { text: 'x' } }), null, 'звук окно делает само');
}

// --- панель → порт → окно ---
{
  const sent: DesktopMsg[] = [];
  const port = { onmessage: null as ((e: MessageEvent) => void) | null, postMessage: (m: DesktopMsg) => sent.push(m), close: () => undefined };
  companion.setBusy(true);
  const stop = startRelay(companion, () => port);
  companion.cue({ motion: 'wave', sayId: 'r:1', say: 'Привет' });
  companion.cue({ say: 'ой', sayId: 'touch:9' });
  port.onmessage!({ data: { type: 'hello' } } as MessageEvent);
  port.onmessage!({ data: { type: 'hello' } } as MessageEvent);
  assert.deepEqual(sent, [
    { type: 'cue', cue: { motion: 'wave', sayId: 'r:1', say: 'Привет' } },
    { type: 'busy', busy: true },
  ], 'на первое «я открыто» — текущее «занята», один раз');
  stop();
  companion.cue({ emotion: 'sad' });
  assert.equal(sent.length, 2, 'после остановки ничего не шлёт');
  companion.setBusy(false);

  const got: CompanionCommand[] = [];
  const off = companion.subscribe((c) => got.push(c));
  applyMsg({ type: 'cue', cue: { emotion: 'happy' } });
  applyMsg({ type: 'busy', busy: true });
  applyMsg({ type: 'stop' });
  applyMsg({ type: 'hello' });
  off();
  assert.deepEqual(got, [{ type: 'cue', cue: { emotion: 'happy' } }, { type: 'busy', busy: true }, { type: 'stop-speaking' }]);
  companion.setBusy(false);
}

// --- «окно открыто» ---
{
  assert.equal(nextHello(0, { type: 'hello' }, 1000), 1000);
  assert.equal(nextHello(1000, { type: 'bye' }, 1200), 0);
  assert.equal(nextHello(1000, { type: 'busy', busy: true }, 1200), 1000);
  assert.equal(desktopOpen(1000, 1000 + HELLO_TTL - 1), true);
  assert.equal(desktopOpen(1000, 1000 + HELLO_TTL + 1), false, 'окно молчит — закрыто (упало, приложение вышло)');
  assert.equal(desktopOpen(0, 5), false);
}

// --- прямоугольники для формы ввода окна ---
{
  assert.deepEqual(pad({ x: 10, y: 20, w: 100, h: 200 }, 5), { x: 5, y: 15, w: 110, h: 210 });
  assert.deepEqual(hitRects([{ x: 1.6, y: 2.2, w: 10.1, h: 0.5 }, null, { x: 1.6, y: 2.2, w: 10.1, h: 3.2 }, { x: NaN, y: 0, w: 5, h: 5 }]), [[1, 2, 11, 4]]);
  assert.equal(sameRects([[0, 0, 10, 10]], [[2, 1, 10, 13]]), true, 'дрожание модели на пару px — не повод слать заново');
  assert.equal(sameRects([[0, 0, 10, 10]], [[0, 0, 10, 20]]), false);
  assert.equal(sameRects([], [[0, 0, 1, 1]]), false);
}

// --- ответ мини-чата → реплика аватара ---
{
  const cue = replyCue({ role: 'avatar', text: '[happy][motion:wave] Привет,\nхозяин! [affection:+2]', ts: 't1' }, parseCues);
  assert.deepEqual(cue, { emotion: 'happy', motion: 'wave', fromTag: true, say: 'Привет, хозяин!', sayId: 'chat:t1' });
  const said = replyCue({ role: 'avatar', text: '[say: Мур] ну и ну', ts: 't2' }, parseCues);
  assert.equal(said.say, 'Мур ну и ну');
  assert.deepEqual(replyCue({ role: 'avatar', text: '[sad]', ts: 't3' }, parseCues), { emotion: 'sad', motion: undefined, fromTag: true }, 'без текста — без облачка и голоса');
  // Поворот по просьбе — в той же реакции (сцена держит угол, ответ к хозяину не разворачивает).
  const turned = replyCue({ role: 'avatar', text: '[turn:back][relaxed] Вот так?', ts: 't4' }, parseCues);
  assert.equal(turned.turn, 'back');
  assert.equal(turned.say, 'Вот так?');
}

// --- мини-чат: открыт по умолчанию, модель ответа в шапке ---
{
  const mem = new Map<string, string>();
  const store = { getItem: (k: string) => mem.get(k) ?? null, setItem: (k: string, v: string) => void mem.set(k, v) };
  assert.equal(readChatOpen(store), true, 'по умолчанию мини-чат открыт');
  saveChatOpen(false, store);
  assert.equal(readChatOpen(store), false, 'закрыли — окно помнит');
  assert.equal(readChatOpen(null), true);
  // Панель: свой ключ, по умолчанию закрыт; окно на рабочем столе от него не зависит.
  assert.equal(readChatOpen(store, PANEL_CHAT_KEY, false), false, 'в панели по умолчанию закрыт');
  saveChatOpen(true, store, PANEL_CHAT_KEY);
  assert.equal(readChatOpen(store, PANEL_CHAT_KEY, false), true, 'открыли в панели — помнит');
  saveChatOpen(false, store);
  assert.equal(readChatOpen(store, PANEL_CHAT_KEY, false), true, 'закрыли в окне — панель не трогается');
  assert.equal(readChatOpen({ getItem: () => { throw new Error('private'); } }, PANEL_CHAT_KEY, false), false);
  assert.equal(
    lastModel([
      { role: 'avatar', text: 'a', ts: '1', model: 'bothub/qwen3-30b-a3b' },
      { role: 'owner', text: 'b', ts: '2' },
      { role: 'avatar', text: 'c', ts: '3', model: 'bothub/glm-4.5-air' },
      { role: 'owner', text: 'd', ts: '4' },
    ]),
    'glm-4.5-air',
  );
}

// --- команды окна: build.rs, обработчик и разрешения согласованы ---
{
  const app = join(here, '../../../desk-rs/crates/desk-app');
  const build = readFileSync(join(app, 'build.rs'), 'utf8');
  const main = readFileSync(join(app, 'src/main.rs'), 'utf8');
  const caps = JSON.parse(readFileSync(join(app, 'capabilities/companion.json'), 'utf8')) as { windows: string[]; permissions: string[] };
  const capsMain = JSON.parse(readFileSync(join(app, 'capabilities/companion-main.json'), 'utf8')) as { windows: string[]; permissions: string[] };
  for (const cmd of ['companion_window', 'companion_drag', 'companion_resize', 'companion_hit']) {
    assert.ok(build.includes(`"${cmd}"`), `build.rs: ${cmd}`);
    assert.ok(main.includes(`companion_window::${cmd}`), `generate_handler: ${cmd}`);
    assert.ok(caps.permissions.includes(`allow-${cmd.replace(/_/g, '-')}`), `capabilities/companion.json: ${cmd}`);
  }
  assert.deepEqual(caps.windows, ['companion']);
  assert.deepEqual([capsMain.windows, capsMain.permissions], [['main'], ['allow-companion-window']], 'панели — только открыть и закрыть окно');
}

// --- мини-чат над экранной клавиатурой ---
{
  // Клавиатуры нет / страница сама ужалась под неё (Chrome на Android) — не поднимаем.
  assert.equal(keyboardLift(780, { height: 844, offsetTop: 0 }), 0);
  // Safari на iPhone: видимая область 844 → 500, низ чата на 780 — поднять на 280.
  assert.equal(keyboardLift(780, { height: 500, offsetTop: 0 }), 280);
  // Видимая область ещё и сдвинута вниз (страницу прокрутили к полю) — подъём меньше.
  assert.equal(keyboardLift(780, { height: 500, offsetTop: 120 }), 160);
  assert.equal(keyboardLift(780.4, { height: 500, offsetTop: 0 }), 281, 'дробные px — вверх, поле не прячется на пиксель');
  assert.equal(keyboardLift(780, null), 0);
  assert.equal(keyboardLift(Number.NaN, { height: 500, offsetTop: 0 }), 0);
}

console.log('companionDesktop: ok');
