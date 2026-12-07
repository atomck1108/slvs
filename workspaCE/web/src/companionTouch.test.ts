// Касания аватара: зона по точке и костям, клик и поглаживание, реакции без повторов, «хватит».
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { motionOpen } from './companion/affection.ts';
import { BUILTIN_MOTIONS } from './companion/motions.ts';
import {
  bodyForward,
  GestureTracker,
  INTIMATE,
  pickIndex,
  rudeTouch,
  SPAM_COUNT,
  SPAM_MS,
  STROKE_PX,
  STROKE_REPEAT_MS,
  TAP_MS,
  TOUCH_ZONES,
  TouchReactor,
  zoneOf,
  type BonePoints,
  type Gesture,
  type TouchZone,
} from './companion/touch.ts';
import { GESTURE_ZONES, TOUCH_LINES, TOUCH_WARM } from './companion/touchLines.ts';
import { EMOTIONS } from './companion/tags.ts';

const rsDir = join(dirname(fileURLToPath(import.meta.url)), '../../../desk-rs/crates/desk-server/src');
const affectionRs = readFileSync(join(rsDir, 'companion/affection.rs'), 'utf8');
const levels: Record<string, number> = {};
for (const m of affectionRs.matchAll(/\("([a-z]+)", (\d+)\)/g)) levels[m[1]] = Number(m[2]);

// --- зоны: модель 1,6 м в A-позе, смотрит на +Z (левая сторона модели — +X) ---
{
  const bones: BonePoints = {
    hips: [0, 0.95, 0],
    spine: [0, 1.05, 0],
    chest: [0, 1.15, 0],
    upperChest: [0, 1.25, 0],
    neck: [0, 1.38, 0],
    head: [0, 1.45, 0],
    leftEye: [0.03, 1.53, 0.07],
    rightEye: [-0.03, 1.53, 0.07],
    leftShoulder: [0.03, 1.33, 0],
    rightShoulder: [-0.03, 1.33, 0],
    leftUpperArm: [0.17, 1.32, 0],
    rightUpperArm: [-0.17, 1.32, 0],
    leftLowerArm: [0.22, 1.08, 0],
    rightLowerArm: [-0.22, 1.08, 0],
    leftHand: [0.25, 0.86, 0],
    rightHand: [-0.25, 0.86, 0],
    leftMiddleDistal: [0.26, 0.78, 0],
    rightMiddleDistal: [-0.26, 0.78, 0],
    leftUpperLeg: [0.09, 0.9, 0],
    rightUpperLeg: [-0.09, 0.9, 0],
    leftLowerLeg: [0.09, 0.5, 0],
    rightLowerLeg: [-0.09, 0.5, 0],
    leftFoot: [0.09, 0.08, 0],
    rightFoot: [-0.09, 0.08, 0],
  };
  const cases: [string, [number, number, number], TouchZone][] = [
    ['макушка', [0, 1.65, 0], 'head'],
    ['затылок высоко', [0, 1.6, -0.08], 'head'],
    ['затылок внизу', [0, 1.5, -0.09], 'nape'],
    ['лоб над глазами', [0, 1.6, 0.09], 'head'],
    ['щека', [0.05, 1.5, 0.08], 'face'],
    ['другая щека', [-0.06, 1.49, 0.07], 'face'],
    ['подбородок сбоку', [0.035, 1.43, 0.08], 'face'],
    ['губы', [0, 1.465, 0.085], 'lips'],
    ['уголок губ', [0.02, 1.46, 0.085], 'lips'],
    ['кончик носа', [0, 1.495, 0.095], 'face'],
    ['подбородок', [0, 1.43, 0.08], 'face'],
    ['волосы сбоку у щеки', [0.08, 1.5, -0.02], 'head'],
    ['под глазом у носа', [0.01, 1.515, 0.09], 'face'],
    ['горло', [0, 1.4, 0.05], 'neck'],
    ['ямка над ключицами', [0, 1.37, 0.05], 'neck'],
    ['шея сзади', [0, 1.4, -0.05], 'nape'],
    ['плечо', [0.1, 1.34, 0], 'shoulder'],
    ['плечо справа', [-0.12, 1.335, 0.02], 'shoulder'],
    ['плечо сзади', [0.1, 1.33, -0.06], 'back'],
    ['лопатки', [0.06, 1.2, -0.1], 'back'],
    ['плечо руки', [0.19, 1.2, 0.03], 'arm'],
    ['рука сзади', [0.22, 1.0, -0.04], 'arm'],
    ['кисть у бедра', [0.25, 0.85, 0.02], 'hand'],
    ['пальцы', [-0.26, 0.79, 0.01], 'hand'],
    ['грудь', [0, 1.18, 0.1], 'chest'],
    ['грудь сбоку', [0.06, 1.16, 0.09], 'chest'],
    ['под грудью', [0, 1.1, 0.1], 'belly'],
    ['живот', [0, 1.0, 0.1], 'belly'],
    ['поясница', [0, 1.0, -0.1], 'lowerBack'],
    ['бедро', [0.09, 0.7, 0.06], 'thigh'],
    ['пах', [0, 0.88, 0.08], 'private'],
    ['сзади ниже пояса', [0, 0.9, -0.1], 'butt'],
    ['ягодица', [0.07, 0.82, -0.09], 'butt'],
    ['бедро сзади', [0.09, 0.65, -0.06], 'thigh'],
    ['колено', [-0.09, 0.5, 0.05], 'leg'],
    ['ступня', [0.09, 0.06, 0.08], 'leg'],
  ];
  for (const [what, p, zone] of cases) assert.equal(zoneOf(p, bones), zone, what);
  // Тело повёрнуто (сам аватар или spin): те же места — те же зоны, спереди/сзади — по телу.
  const rotY = (v: readonly [number, number, number], a: number): [number, number, number] => [v[0] * Math.cos(a) + v[2] * Math.sin(a), v[1], -v[0] * Math.sin(a) + v[2] * Math.cos(a)];
  for (const deg of [45, 90, 180, -60, -135]) {
    const a = (deg * Math.PI) / 180;
    const turned: BonePoints = Object.fromEntries(Object.entries(bones).map(([k, v]) => [k, v && rotY(v, a)]));
    const f = bodyForward(turned);
    assert.ok(Math.abs(f[0] - Math.sin(a)) < 1e-9 && Math.abs(f[2] - Math.cos(a)) < 1e-9, `${deg}°: направление тела`);
    for (const [what, p, zone] of cases) assert.equal(zoneOf(rotY(p, a), turned), zone, `${deg}°: ${what}`);
  }
  // Спиной к камере: точка ближе к камере на спине — спина, а не грудь.
  const back: BonePoints = Object.fromEntries(Object.entries(bones).map(([k, v]) => [k, v && rotY(v, Math.PI)]));
  assert.equal(zoneOf([0, 1.18, 0.1], back), 'back');
  assert.equal(zoneOf([0, 0.9, 0.1], back), 'butt');
  assert.equal(zoneOf([0, 1.5, 0.09], back), 'nape');
  assert.equal(zoneOf([0, 1, 0], {}), null, 'без костей — мимо');
  // Без глаз (модель без костей глаз) — щёки всё равно лицо.
  const noEyes = { ...bones, leftEye: undefined, rightEye: undefined };
  assert.equal(zoneOf([0.05, 1.5, 0.08], noEyes), 'face');
  assert.equal(zoneOf([0, 1.65, 0], noEyes), 'head');
  // Зоны как на сервере.
  const m = /TOUCH_ZONES: \[[^\]]+\] = \[([^\]]+)\]/.exec(affectionRs);
  assert.ok(m);
  assert.deepEqual(
    m[1].split(',').map((x) => x.trim().replace(/"/g, '')).filter(Boolean),
    [...TOUCH_ZONES],
  );
}

// --- жест: клик и поглаживание ---
{
  const g = new GestureTracker();
  g.down(100, 100, 0, 'head');
  assert.equal(g.up(120), 'head', 'быстро отпустил — клик');
  g.down(100, 100, 0, 'face');
  g.move(104, 103, 50, 'face');
  assert.equal(g.up(200), 'face', 'дрожь пальца — всё ещё клик');
  g.down(100, 100, 0, 'head');
  assert.equal(g.up(TAP_MS + 100), null, 'долгое нажатие — не клик');
  g.down(100, 100, 0, 'head');
  g.move(130, 100, 50, null);
  assert.equal(g.up(100), null, 'сдвинул — не клик');

  // Поглаживание: путь по модели; вне модели путь не копится.
  g.down(100, 100, 0, 'head');
  assert.equal(g.move(100 + STROKE_PX, 100, 100, null), null, 'мимо модели — не гладит');
  let out: TouchZone | null = null;
  let x = 100 + STROKE_PX;
  let t = 100;
  for (let i = 0; i < 10 && !out; i++) {
    x += i % 2 ? -12 : 12;
    t += 30;
    out = g.move(x, 100, t, 'head');
  }
  assert.equal(out, 'head', 'туда-сюда по голове — поглаживание');
  assert.equal(g.stroking, 'head');
  // Продолжает гладить — повтор не раньше STROKE_REPEAT_MS.
  let again = 0;
  for (let i = 0; i < 400; i++) {
    t += 20;
    x += i % 2 ? -15 : 15;
    if (g.move(x, 100, t, 'face')) again += 1;
  }
  assert.ok(again >= 1 && again <= Math.ceil((400 * 20) / STROKE_REPEAT_MS), `повторы поглаживания редкие: ${again}`);
  assert.equal(g.up(t + 10), null, 'после поглаживания отпустил — не клик');
  // Прокрутка пальцем: браузер забрал жест.
  g.down(100, 100, 0, 'belly');
  g.cancel();
  assert.equal(g.up(50), null, 'pointercancel — ничего');
  assert.equal(g.active, false);
}

// --- выбор фразы без повтора подряд ---
{
  for (let n = 2; n <= 5; n++)
    for (let last = 0; last < n; last++)
      for (const r of [0, 0.2, 0.5, 0.8, 0.999]) {
        const i = pickIndex(n, last, r);
        assert.ok(i >= 0 && i < n && i !== last, `n=${n} last=${last} r=${r} → ${i}`);
      }
  assert.equal(pickIndex(1, 0, 0.7), 0);
  assert.equal(pickIndex(3, undefined, 0.999), 2);
}

// --- набор фраз: варианты, эмоции и движения существуют ---
{
  for (const [key, tiers] of Object.entries(TOUCH_LINES))
    for (const [tier, beat] of Object.entries(tiers)) {
      assert.ok(beat.lines.length >= 2, `${key}.${tier}: несколько вариантов`);
      assert.ok((EMOTIONS as readonly string[]).includes(beat.emotion), `${key}.${tier}: эмоция`);
      for (const m of beat.motions) assert.ok((BUILTIN_MOTIONS as readonly string[]).includes(m), `${key}.${tier}: движение ${m}`);
    }
}

// --- реакции: по зоне и жесту разные, без повторов, «хватит», неуместная зона ---
{
  const r = new TouchReactor();
  let now = 0;
  const react = (zone: TouchZone, gesture: Gesture, level: number) => {
    now += SPAM_MS; // редкие касания — не спам
    return r.react(zone, gesture, level, levels, now, () => 0.5);
  };
  const seen = new Map<string, string>();
  for (const level of [10, 70])
    for (const zone of ['head', 'face', 'arm', 'belly'] as const)
      for (const gesture of ['tap', 'stroke'] as const) {
        const res = react(zone, gesture, level);
        assert.equal(res.kind, 'pleasant');
        assert.equal(res.key, `${zone}.${gesture}`);
        assert.ok(res.reaction.emotion && res.reaction.say, `${zone}.${gesture}: эмоция и фраза`);
        if (res.reaction.motion) assert.ok(motionOpen(res.reaction.motion, level, levels), `${level}: ${res.reaction.motion} открыто`);
        seen.set(`${level}:${zone}.${gesture}`, `${res.reaction.emotion}|${res.reaction.motion ?? ''}|${res.reaction.say}`);
      }
  for (const level of [10, 70]) {
    const own = [...seen].filter(([k]) => k.startsWith(`${level}:`)).map(([, v]) => v);
    assert.equal(new Set(own).size, own.length, `${level}: голова, щека, рука, тело — клик и поглаживание разные`);
  }
  // Тёплые касания при высокой симпатии — с движением.
  assert.ok(react('head', 'stroke', 70).reaction.motion, 'гладят голову — движение есть');

  // Одна зона много раз — фраза не повторяется подряд.
  const r2 = new TouchReactor();
  let prev = '';
  let rnd = 0;
  for (let i = 0; i < 60; i++) {
    rnd = (rnd + 0.37) % 1;
    const res = r2.react('head', 'tap', 50, levels, i * SPAM_MS, () => rnd);
    assert.notEqual(res.reaction.say, prev, `повтор подряд на ${i}`);
    prev = res.reaction.say ?? '';
  }

  // Спам: SPAM_COUNT касаний подряд — «хватит», и на сервер его не шлём (kind enough).
  const r3 = new TouchReactor();
  const kinds = Array.from({ length: SPAM_COUNT + 2 }, (_, i) => r3.react('face', 'tap', 70, levels, 1000 + i * 300).kind);
  assert.deepEqual(kinds.slice(0, SPAM_COUNT - 1), Array(SPAM_COUNT - 1).fill('pleasant'));
  assert.deepEqual(kinds.slice(SPAM_COUNT - 1), ['enough', 'enough', 'enough']);
  const calm = r3.react('face', 'tap', 70, levels, 1000 + SPAM_COUNT * 300 + SPAM_MS + 10);
  assert.equal(calm.kind, 'pleasant', 'отдохнула — снова рада');

  // Неуместная зона: смущение при высокой симпатии, недовольство при низкой — резче.
  const r4 = new TouchReactor();
  const low = r4.react('private', 'tap', 5, levels, 0);
  const high = r4.react('private', 'stroke', 90, levels, SPAM_MS * 2);
  assert.equal(low.kind, 'rude');
  assert.equal(high.kind, 'rude');
  assert.equal(low.reaction.emotion, 'angry', 'низкая симпатия — злится');
  assert.equal(high.reaction.emotion, 'surprised', 'высокая — смущается');
  assert.ok(low.reaction.motion && motionOpen(low.reaction.motion, 5, levels), 'холодно — топает или мотает головой');
  assert.equal(high.reaction.motion, 'shy', 'близки — смущённо прячется');

  // Ягодицы и грудь — как пах: неуместно, своя фраза; бёдра — неуместно, пока не близки.
  const r5 = new TouchReactor();
  let t5 = 0;
  const once = (zone: TouchZone, gesture: Gesture, level: number) => r5.react(zone, gesture, level, levels, (t5 += SPAM_MS));
  for (const zone of ['butt', 'chest'] as const) {
    for (const level of [5, 90]) {
      const res = once(zone, 'stroke', level);
      assert.equal(res.kind, 'rude', `${zone} ${level}`);
      assert.equal(res.key, zone);
      assert.ok(TOUCH_LINES[zone][level >= TOUCH_WARM ? 'high' : 'low'].lines.includes(res.reaction.say ?? ''));
    }
  }
  assert.equal(once('thigh', 'tap', TOUCH_WARM - 1).kind, 'rude');
  assert.equal(once('thigh', 'tap', TOUCH_WARM).kind, 'pleasant');
  const massage = once('back', 'stroke', 70);
  assert.equal(massage.kind, 'pleasant');
  assert.equal(massage.reaction.emotion, 'relaxed', 'спинку гладят — расслабилась');
  assert.equal(once('lowerBack', 'stroke', 70).reaction.emotion, 'relaxed');
  const kiss = once('lips', 'tap', 90);
  assert.equal(kiss.kind, 'pleasant');
  assert.ok(TOUCH_LINES['lips.tap'].high.lines.includes(kiss.reaction.say ?? ''), 'губы — свои фразы');
  assert.equal(once('lips', 'stroke', 5).reaction.emotion, 'surprised', 'холодно — смущается');
  for (const zone of ['nape', 'neck', 'hand', 'leg', 'belly'] as const) assert.equal(once(zone, 'tap', 50).kind, 'pleasant', zone);
  // Каждая зона — с фразами: жестовые — на оба жеста, интимные — одна.
  for (const zone of TOUCH_ZONES) {
    if (INTIMATE.includes(zone)) assert.ok(TOUCH_LINES[zone as keyof typeof TOUCH_LINES], zone);
    else {
      assert.ok((GESTURE_ZONES as readonly string[]).includes(zone), zone);
      for (const g of ['tap', 'stroke']) assert.ok(TOUCH_LINES[`${zone}.${g}` as keyof typeof TOUCH_LINES], `${zone}.${g}`);
    }
  }
  assert.ok(rudeTouch('private', 99) && !rudeTouch('head', 0));
  for (const zone of INTIMATE) assert.ok(!rudeTouch(zone, 100), `${zone}: на 100 не неуместно`);
}

console.log('companion touch: ok');
