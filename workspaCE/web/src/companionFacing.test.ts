// Повороты аватара всем телом (companion/facing.ts): чистая логика, без three.js.
import assert from 'node:assert/strict';

import {
  BACK,
  COMMAND_HOLD,
  commandTurn,
  MAX_SPEED,
  NECK_MAX,
  TOUCH_CALM,
  attending,
  awayYaw,
  eyesAway,
  facingMode,
  facingStep,
  glanceTwist,
  initialFacing,
  pickTurn,
  turnAngle,
  turnSway,
  type FacingMode,
  type FacingSignals,
  type FacingState,
} from './companion/facing.ts';

const DEG = Math.PI / 180;

/** Детерминированный генератор (LCG) для прогонов. */
function rng(seed: number) {
  let s = seed >>> 0;
  return () => {
    s = (s * 1664525 + 1013904223) >>> 0;
    return s / 2 ** 32;
  };
}

/** Прогнать `sec` секунд по 1/30 с; `sig(t)` — сигналы на кадр; `seen(s, t)` — каждый кадр. */
function run(s: FacingState, t0: number, sec: number, mode: FacingMode, rand: () => number, sig: (t: number) => FacingSignals = () => ({}), seen?: (s: FacingState, t: number, prev: FacingState) => void) {
  const dt = 1 / 30;
  let t = t0;
  for (let i = 0; i < Math.round(sec / dt); i++) {
    t += dt;
    const prev = s;
    s = facingStep(s, t, dt, sig(t), mode, rand);
    seen?.(s, t, prev);
  }
  return { s, t };
}

// --- режимы ---
assert.equal(facingMode(true, false), 'full');
assert.equal(facingMode(false, false), 'calm');
assert.equal(facingMode(true, true), 'off');

// --- выбор поворота: диапазоны и частоты ---
{
  const r = rng(1);
  const n = 20000;
  const kinds = { front: 0, slight: 0, profile: 0, back: 0 };
  for (let i = 0; i < n; i++) {
    const turn = pickTurn(r(), r(), r(), 'full');
    const a = Math.abs(turn.yaw) / DEG;
    if (turn.back) {
      kinds.back++;
      assert.equal(Math.abs(turn.yaw), BACK);
      assert.ok(turn.hold >= 2 && turn.hold <= 4, 'спиной — ненадолго');
    } else {
      assert.ok(turn.hold >= 12 && turn.hold <= 35, `пауза ${turn.hold}`);
      if (a === 0) kinds.front++;
      else if (a >= 20 && a <= 40) kinds.slight++;
      else if (a >= 60 && a <= 90) kinds.profile++;
      else assert.fail(`угол вне диапазонов: ${a}`);
    }
  }
  assert.ok(Math.abs(kinds.front / n - 0.2) < 0.02, `лицом ${kinds.front}`);
  assert.ok(Math.abs(kinds.slight / n - 0.35) < 0.02, `чуть в сторону ${kinds.slight}`);
  assert.ok(Math.abs(kinds.profile / n - 0.35) < 0.02, `профиль ${kinds.profile}`);
  assert.ok(Math.abs(kinds.back / n - 0.1) < 0.02, `спиной ${kinds.back}`);
  // В обе стороны.
  let left = 0;
  for (let i = 0; i < 2000; i++) if (pickTurn(0.4, r(), 0.5, 'full').yaw > 0) left++;
  assert.ok(left > 800 && left < 1200);
}
// После спины — не спиной снова.
assert.equal(pickTurn(0.95, 0.3, 0.5, 'full', true).back, false);
assert.equal(pickTurn(0.95, 0.3, 0.5, 'full', false).back, true);
// Спокойный режим: меньше, реже, без спины.
{
  const r = rng(2);
  for (let i = 0; i < 5000; i++) {
    const turn = pickTurn(r(), r(), r(), 'calm');
    assert.equal(turn.back, false);
    assert.ok(Math.abs(turn.yaw) <= 35 * DEG + 1e-9);
    assert.ok(turn.hold >= 30 && turn.hold <= 70);
  }
}
assert.equal(pickTurn(0.99, 0.9, 0.9, 'off').yaw, 0);

// --- шаг: сама поворачивается в покое, плавно ---
{
  const rand = rng(3);
  let maxYaw = 0;
  let turns = 0;
  let wasBack = false;
  let backSince = -1;
  const { s } = run(initialFacing(0), 0, 600, 'full', rand, () => ({}), (s, t, prev) => {
    // Скорость ограничена, без скачков угла.
    assert.ok(Math.abs(s.vel) <= MAX_SPEED + 1e-9);
    assert.ok(Math.abs(s.yaw - prev.yaw) <= MAX_SPEED / 30 + 1e-9, 'без рывков');
    // Ускорение ограничено (плавный разгон).
    assert.ok(Math.abs(s.vel - prev.vel) < 0.35, `рывок скорости ${s.vel - prev.vel}`);
    maxYaw = Math.max(maxYaw, Math.abs(s.yaw));
    if (s.target !== prev.target) turns++;
    if (s.back && !wasBack) backSince = t;
    if (!s.back && wasBack) assert.ok(t - backSince <= 4.1, 'спиной недолго');
    wasBack = s.back;
  });
  assert.ok(turns >= 10, `поворотов за 10 минут: ${turns}`);
  assert.ok(maxYaw > 60 * DEG, 'бывает вполоборота и в профиль');
  assert.ok(Number.isFinite(s.yaw));
}
// Доходит до цели и стоит.
{
  const s0 = { ...initialFacing(0), target: 45 * DEG, nextAt: 1000 };
  const { s } = run(s0, 0, 5, 'full', rng(4));
  assert.ok(Math.abs(s.yaw - 45 * DEG) < 0.5 * DEG, `${s.yaw / DEG}`);
  // Без перерегулирования.
  let over = 0;
  run(s0, 0, 5, 'full', rng(4), () => ({}), (x) => (over = Math.max(over, x.yaw)));
  assert.ok(over <= 45 * DEG + 1e-6);
}

// --- к хозяину лицом: каждый сигнал ---
for (const sig of ['speaking', 'reply', 'busyStart'] as const) {
  assert.ok(attending({ [sig]: true }), sig);
  const s0 = { ...initialFacing(0), yaw: 80 * DEG, target: 80 * DEG, nextAt: 1000 };
  // Сигнал держится 0.2 с (разовые — один кадр), потом тишина.
  const { s, t } = run(s0, 0, 4, 'full', rng(5), (t) => (t < (sig === 'reply' || sig === 'busyStart' ? 0.04 : 0.2) ? { [sig]: true } : {}));
  assert.equal(s.target, 0, `${sig}: цель — лицом`);
  assert.ok(Math.abs(s.yaw) < 3 * DEG, `${sig}: повернулась лицом (${s.yaw / DEG}°)`);
  // После взаимодействия ещё стоит лицом (пауза 8–15 с от последнего сигнала).
  assert.ok(s.nextAt >= 8 && s.nextAt <= 15.3, `${sig}: пауза ${s.nextAt}`);
  const later = run(s, t, 3, 'full', rng(6));
  assert.equal(later.s.target, 0);
}
// Спиной — тоже возвращается, и быстро.
{
  const s0 = { ...initialFacing(0), yaw: BACK, target: BACK, back: true, nextAt: 1000 };
  const { s } = run(s0, 0, 3, 'full', rng(7), (t) => ({ reply: t < 0.04 }));
  assert.ok(Math.abs(s.yaw) < 5 * DEG);
  assert.equal(s.back, false);
}
// Касание и поглаживание тело не разворачивают: поворот держится (и спиной), новый не начинается.
{
  assert.equal(attending({ touch: true }), false);
  assert.equal(attending({ hover: true }), false);
  assert.equal(attending({ motion: true }), false, 'поза — при нынешнем угле');
  for (const [yaw, sig] of [[BACK, 'touch'], [70 * DEG, 'touch'], [-30 * DEG, 'touch'], [60 * DEG, 'motion'], [-90 * DEG, 'motion']] as const) {
    const s0 = { ...initialFacing(0), yaw, target: yaw, back: yaw === BACK, nextAt: 1 };
    const { s, t } = run(s0, 0, 60, 'full', rng(12), () => ({ [sig]: true }));
    assert.equal(s.target, yaw, 'гладят — стоит как стояла');
    assert.ok(Math.abs(s.yaw - yaw) < 1e-6);
    // Отпустили — новый поворот не сразу.
    const after = run(s, t, TOUCH_CALM - 0.5, 'full', rng(13));
    assert.equal(after.s.target, yaw, 'после касания — ещё пауза');
  }
}
// Курсор над моделью: тело не поворачивается, но повёрнутая сразу оглядывается.
{
  const s0 = { ...initialFacing(0), yaw: 80 * DEG, target: 80 * DEG, nextAt: 1000, glanceAt: 1000 };
  const { s } = run(s0, 0, 2, 'full', rng(14), () => ({ hover: true }));
  assert.equal(s.target, 80 * DEG, 'курсор — тело на месте');
  assert.ok(s.glance > 0.9, `оглянулась на курсор: ${s.glance}`);
  const away = run(s, 2, 3, 'full', rng(14));
  assert.ok(away.s.glance < 0.1, 'курсор ушёл — отвернулась обратно');
}
// Пока сигнал держится (говорит, движение) — не уходит, даже если подошло время поворота.
{
  const s0 = { ...initialFacing(0), nextAt: 0 };
  const { s } = run(s0, 0, 60, 'full', rng(8), () => ({ speaking: true }));
  assert.equal(s.target, 0);
  assert.ok(Math.abs(s.yaw) < 1e-6);
}
// Без поворотов («уменьшить движение»): возвращается лицом и стоит.
{
  const s0 = { ...initialFacing(0), yaw: 30 * DEG, target: 30 * DEG, nextAt: 0 };
  const { s } = run(s0, 0, 300, 'off', rng(9));
  assert.ok(Math.abs(s.yaw) < 1e-6);
  assert.equal(s.glance, 0);
}
// Спокойный режим: реже и меньше.
{
  let turnsCalm = 0;
  let max = 0;
  run(initialFacing(0), 0, 600, 'calm', rng(10), () => ({}), (s, _t, prev) => {
    if (s.target !== prev.target) turnsCalm++;
    max = Math.max(max, Math.abs(s.yaw));
  });
  let turnsFull = 0;
  run(initialFacing(0), 0, 600, 'full', rng(10), () => ({}), (s, _t, prev) => {
    if (s.target !== prev.target) turnsFull++;
  });
  assert.ok(turnsCalm < turnsFull, `${turnsCalm} < ${turnsFull}`);
  assert.ok(max <= 35 * DEG + 1e-6);
}

// --- оглядывается на хозяина, повёрнутая ---
{
  const s0 = { ...initialFacing(0), yaw: 70 * DEG, target: 70 * DEG, nextAt: 1000 };
  let peak = 0;
  run(s0, 0, 40, 'full', rng(11), () => ({}), (s) => (peak = Math.max(peak, s.glance)));
  assert.ok(peak > 0.8, `оглянулась: ${peak}`);
  // Лицом — не оглядывается.
  let still = 0;
  run({ ...initialFacing(0), nextAt: 1000 }, 0, 40, 'full', rng(11), () => ({}), (s) => (still = Math.max(still, s.glance)));
  assert.equal(still, 0);
}
// Шея: суммарный поворот не больше 70°, в сторону хозяина.
{
  for (const yaw of [30 * DEG, 90 * DEG, -90 * DEG, BACK, -BACK]) {
    const tw = glanceTwist(yaw, 1);
    const total = tw.spine + tw.chest + tw.neck + tw.head;
    assert.ok(Math.abs(total) <= NECK_MAX + 1e-9, `шея ${total / DEG}°`);
    assert.ok(Math.sign(total) === -Math.sign(yaw), 'к хозяину');
    assert.ok(Math.abs(tw.head) < 30 * DEG, 'голова отдельно не выкручивается');
  }
  const small = glanceTwist(30 * DEG, 1);
  assert.ok(Math.abs(small.spine + small.chest + small.neck + small.head + 30 * DEG) < 1e-9, 'малый поворот — целиком');
  const half = glanceTwist(30 * DEG, 0.5);
  assert.ok(Math.abs(half.head - small.head / 2) < 1e-9);
  assert.deepEqual(glanceTwist(1, 0), { spine: -0, chest: -0, neck: -0, head: -0 });
}
// Глаза: лицом — на хозяина, отвернулась — вперёд.
assert.equal(eyesAway(0), 0);
assert.equal(eyesAway(20 * DEG), 0);
assert.equal(eyesAway(-60 * DEG), 1);
assert.ok(eyesAway(37 * DEG) > 0 && eyesAway(37 * DEG) < 1);
// Позы спиной: доворот до 180° от любого угла, кратчайшим путём.
for (const yaw of [0, 0.3, -0.3, 2, -2, Math.PI]) {
  const net = yaw + awayYaw(yaw);
  assert.ok(Math.abs(Math.cos(net) + 1) < 1e-9, `спиной от ${yaw}`);
  assert.ok(Math.abs(awayYaw(yaw)) <= Math.PI + 1e-9, 'не больше полуоборота');
}
assert.ok(Math.abs(awayYaw(Math.PI)) < 1e-9, 'уже спиной — не крутится');
// Перенос веса — малый и по знаку скорости.
assert.ok(turnSway(MAX_SPEED) <= 0.05 && turnSway(-10) >= -0.05 && turnSway(0) === 0);

// --- поворот по команде `[turn:…]` ---
{
  assert.equal(turnAngle('front'), 0);
  assert.equal(turnAngle('left'), 90 * DEG, '«+» — к своей левой руке');
  assert.equal(turnAngle('right'), -90 * DEG);
  assert.equal(turnAngle('BACK'), 180 * DEG);
  assert.equal(turnAngle('-45'), -45 * DEG);
  assert.equal(turnAngle('300'), 180 * DEG, 'больше 180° — до 180°');
  assert.equal(turnAngle('spin'), null);

  // Повернулась и держит: речь, реплики из того же ответа, «занята», касание, поза — угол не сбивают.
  const s0 = commandTurn(initialFacing(0), 0, BACK);
  let maxDev = 0;
  const { s, t } = run(s0, 0, COMMAND_HOLD - 1, 'full', rng(21), (t) => ({ speaking: t > 3 && t < 9, nudge: t > 4 && t < 4.05, busyStart: t > 6 && t < 6.05, touch: t > 10 && t < 12, motion: t > 14 && t < 16 }), (x, tt) => {
    if (tt > 4) maxDev = Math.max(maxDev, Math.abs(x.yaw - BACK));
  });
  assert.equal(s.target, BACK, 'держит угол команды');
  assert.ok(maxDev < 2 * DEG, `за 4 с дошла и стоит спиной (${maxDev / DEG}°)`);
  // Время вышло — дальше сама (новый выбор не раньше конца команды).
  assert.equal(s.nextAt, COMMAND_HOLD);
  const after = run(s, t, 3, 'full', rng(22));
  assert.ok(after.s.cmdUntil <= after.t, 'команда кончилась');
  // В режиме без поворотов команда всё равно выполняется (хозяин попросил).
  const off = run(commandTurn(initialFacing(0), 0, 90 * DEG), 0, 6, 'off', rng(23));
  assert.ok(Math.abs(off.s.yaw - 90 * DEG) < 2 * DEG, `«уменьшить движение» — по просьбе всё равно (${off.s.yaw / DEG})`);
  // Новый ответ отменяет команду — к хозяину.
  const next = run(commandTurn(initialFacing(0), 0, -90 * DEG), 0, 4, 'full', rng(24), (t) => ({ reply: t > 3 && t < 3.04 }));
  assert.equal(next.s.target, 0);
  assert.equal(next.s.cmdUntil, 0);
  // Повёрнутая по команде иногда оглядывается.
  let peak = 0;
  run(commandTurn(initialFacing(0), 0, 90 * DEG), 0, 30, 'full', rng(25), () => ({}), (x) => (peak = Math.max(peak, x.glance)));
  assert.ok(peak > 0.8, 'оглядывается');
}

console.log('companionFacing: ok');
