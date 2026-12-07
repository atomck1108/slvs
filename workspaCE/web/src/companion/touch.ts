// Касания аватара: зона по точке попадания луча и костям VRM, жест (клик или поглаживание), выбор
// реакции по зоне, симпатии и частоте касаний. Чистые функции без three.js (тест:
// companionTouch.test.ts). Луч и кости — `stage.ts` (`pick`), события указателя — `touchInput.ts`,
// фразы — `touchLines.ts`. Симпатию меняет сервер с лимитом (`POST /api/companion/touch`).

import { motionOpen, type Levels } from './affection.ts';
import type { Reaction } from './reactions.ts';
import { TOUCH_LINES, TOUCH_WARM, type TouchBeat, type TouchLineKey } from './touchLines.ts';

/**
 * Зоны касания (как `TOUCH_ZONES` в `affection.rs`). Спереди и сзади — по направлению тела (аватар
 * поворачивается сам), не по камере. Интимные (`INTIMATE`): грудь, ягодицы, бёдра, `private` — пах.
 */
export const TOUCH_ZONES = [
  'head', 'face', 'lips', 'neck', 'nape', 'shoulder', 'back', 'arm', 'hand',
  'chest', 'belly', 'lowerBack', 'butt', 'thigh', 'leg', 'private',
] as const;
export type TouchZone = (typeof TOUCH_ZONES)[number];
export type Gesture = 'tap' | 'stroke';
export type Vec3 = readonly [number, number, number];

/** Интимные зоны: одна фраза на клик и поглаживание (`touchLines.ts`), неуместны — `rudeTouch`. */
export const INTIMATE: readonly TouchZone[] = ['chest', 'butt', 'thigh', 'private'];

/**
 * Неуместное касание (отнимает симпатию, как `rude_touch` в `affection.rs`): грудь, ягодицы и пах —
 * всегда; бёдра — пока симпатия ниже `TOUCH_WARM` (близким можно). На полной симпатии (100)
 * неуместных касаний нет.
 */
export function rudeTouch(zone: TouchZone, level: number): boolean {
  if (level >= 100) return false;
  if (zone === 'thigh') return level < TOUCH_WARM;
  return zone === 'chest' || zone === 'butt' || zone === 'private';
}

/**
 * Мировые позиции костей VRM (сырые, в позе кадра). Направление тела — по костям (плечи, бёдра),
 * так что поворот корня, spin и sit учитываются сами.
 */
export type BonePoints = Partial<Record<string, Vec3>>;

/** Часть скелета отрезка: по ней и высоте точки — зона. */
type Part = 'torso' | 'neck' | 'shoulder' | 'arm' | 'hand' | 'upperLeg' | 'lowerLeg';

/** Отрезки скелета: кость → кость и часть. */
const SEGMENTS: [string, string, Part][] = [
  ['hips', 'spine', 'torso'],
  ['spine', 'chest', 'torso'],
  ['chest', 'upperChest', 'torso'],
  ['upperChest', 'neck', 'torso'],
  ['chest', 'neck', 'torso'],
  ['neck', 'head', 'neck'],
  ['leftShoulder', 'leftUpperArm', 'shoulder'],
  ['rightShoulder', 'rightUpperArm', 'shoulder'],
  ['leftUpperArm', 'leftLowerArm', 'arm'],
  ['rightUpperArm', 'rightLowerArm', 'arm'],
  ['leftLowerArm', 'leftHand', 'arm'],
  ['rightLowerArm', 'rightHand', 'arm'],
  ['leftHand', 'leftMiddleDistal', 'hand'],
  ['rightHand', 'rightMiddleDistal', 'hand'],
  ['hips', 'leftUpperLeg', 'upperLeg'],
  ['hips', 'rightUpperLeg', 'upperLeg'],
  ['leftUpperLeg', 'leftLowerLeg', 'upperLeg'],
  ['rightUpperLeg', 'rightLowerLeg', 'upperLeg'],
  ['leftLowerLeg', 'leftFoot', 'lowerLeg'],
  ['rightLowerLeg', 'rightFoot', 'lowerLeg'],
];

/** Какие кости нужны `zoneOf`. */
export const TOUCH_BONES: readonly string[] = [...new Set(['head', 'neck', 'leftEye', 'rightEye', 'hips', ...SEGMENTS.flatMap(([a, b]) => [a, b])])];

function sub(a: Vec3, b: Vec3): Vec3 {
  return [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
}

function dot(a: Vec3, b: Vec3): number {
  return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

/** Ближайшая точка отрезка `a`–`b` к `p` и доля пути `t` (0 — у `a`, 1 — у `b`). */
function nearest(p: Vec3, a: Vec3, b: Vec3): { q: Vec3; t: number; d: number } {
  const ab = sub(b, a);
  const len = dot(ab, ab);
  const t = len > 0 ? Math.max(0, Math.min(1, dot(sub(p, a), ab) / len)) : 0;
  const q: Vec3 = [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t];
  const d = sub(p, q);
  return { q, t, d: Math.sqrt(dot(d, d)) };
}

/** Расстояние от точки до отрезка. */
export function segmentDistance(p: Vec3, a: Vec3, b: Vec3): number {
  return nearest(p, a, b).d;
}

/** Горизонтальный единичный вектор (или `null`, если почти вертикальный). */
function flat(v: Vec3): Vec3 | null {
  const n = Math.hypot(v[0], v[2]);
  return n > 1e-6 ? [v[0] / n, 0, v[2] / n] : null;
}

/**
 * Куда смотрит тело: перпендикуляр к линии «правое → левое» (плечи, иначе бёдра) в горизонтали.
 * У VRM левая сторона модели — +X, когда она смотрит на +Z; без костей — +Z.
 */
export function bodyForward(bones: BonePoints): Vec3 {
  for (const [l, r] of [['leftUpperArm', 'rightUpperArm'], ['leftShoulder', 'rightShoulder'], ['leftUpperLeg', 'rightUpperLeg']]) {
    const a = bones[l];
    const b = bones[r];
    if (!a || !b) continue;
    const side = flat(sub(a, b));
    // forward = side × up = (−side.z, 0, side.x)
    if (side) return [-side[2], 0, side[0]];
  }
  return [0, 0, 1];
}

/** Куда смотрит лицо: от головы к глазам (если глаза заметно впереди), иначе как тело. */
function headForward(bones: BonePoints, body: Vec3): Vec3 {
  const { head, leftEye, rightEye } = bones;
  if (head && leftEye && rightEye) {
    const mid: Vec3 = [(leftEye[0] + rightEye[0]) / 2, (leftEye[1] + rightEye[1]) / 2, (leftEye[2] + rightEye[2]) / 2];
    const d = sub(mid, head);
    const f = Math.hypot(d[0], d[2]) > 0.015 ? flat(d) : null;
    // Глаза почти в центре головы (у некоторых моделей) — направление тела надёжнее.
    if (f && dot(f, body) > -0.2) return f;
  }
  return body;
}

/**
 * Губы: у VRM нет кости рта — место по глазам и шее. Единица — высота от кости шеи до костей глаз
 * (кости глаз — центры глазных яблок, у VRoid они вдвое ближе друг к другу, чем зрачки, поэтому
 * расстояние между ними не годится). Замер в мировых координатах на стенде (VRM 1.0 и 0.x): линия рта
 * на 0,43–0,46 единицы ниже глаз, кончик носа — на 0,21–0,31, край подбородка — на 0,67; полуширина
 * рта — 0,10–0,18. Губы — ниже глаз на `top`…`bottom` единицы и не дальше `side` от середины лица (по
 * линии глаз, с поворотом головы).
 */
export const LIPS = { side: 0.17, top: 0.36, bottom: 0.56 };

function onLips(hit: Vec3, bones: BonePoints): boolean {
  const { leftEye: l, rightEye: r, neck } = bones;
  if (!l || !r || !neck) return false;
  const side = flat(sub(l, r));
  const mid: Vec3 = [(l[0] + r[0]) / 2, (l[1] + r[1]) / 2, (l[2] + r[2]) / 2];
  const unit = mid[1] - neck[1];
  if (unit < 1e-3 || !side) return false;
  const lat = Math.abs(dot(sub(hit, mid), side));
  const drop = mid[1] - hit[1];
  return lat <= unit * LIPS.side && drop >= unit * LIPS.top && drop <= unit * LIPS.bottom;
}

const avgY = (bones: BonePoints, a: string, b: string): number | undefined => {
  const p = bones[a];
  const q = bones[b];
  return p && q ? (p[1] + q[1]) / 2 : (p ?? q)?.[1];
};

/**
 * Зона по точке попадания луча. Спереди и сзади — относительно направления тела (`bodyForward`) и
 * лица. Выше шеи — голова: спереди и не выше глаз — лицо, сзади ниже глаз — затылок/шея сзади
 * (`nape`), иначе макушка; спереди у середины ниже глаз — губы (`LIPS`). Корпус по высоте костей: шея (выше середины «плечи — шея»), грудь (выше
 * границы между `spine` и `chest`), живот — до бёдер; сзади — `nape`, спина, поясница. Ниже бёдер:
 * сзади — ягодицы, спереди между ног — пах (`private`), остальное до колен — бёдра, ниже — ноги.
 */
export function zoneOf(hit: Vec3, bones: BonePoints): TouchZone | null {
  const fwd = bodyForward(bones);
  const head = bones.head;
  const neck = bones.neck ?? bones.upperChest;
  if (head && neck && hit[1] > Math.min(head[1], neck[1] + (head[1] - neck[1]) * 0.6)) {
    // Размер головы: от шеи до головы — около трети её высоты.
    const unit = Math.max(0.03, head[1] - neck[1]);
    const eyes = bones.leftEye && bones.rightEye ? (bones.leftEye[1] + bones.rightEye[1]) / 2 : head[1] + unit * 1.1;
    const rel = sub(hit, head);
    const along = dot(rel, headForward(bones, fwd));
    if (along > unit * 0.35 && hit[1] < eyes + unit * 0.15) return onLips(hit, bones) ? 'lips' : 'face';
    // Затылок — явно сзади (волосы сбоку у щеки — ещё голова).
    if (along < -unit * 0.2 && along < -0.6 * Math.hypot(rel[0], rel[2]) && hit[1] < eyes) return 'nape';
    return 'head';
  }
  let best: { part: Part; d: number; q: Vec3; t: number; from: string } | null = null;
  for (const [from, to, part] of SEGMENTS) {
    const a = bones[from];
    const b = bones[to];
    if (!a || !b) continue;
    const n = nearest(hit, a, b);
    if (!best || n.d < best.d) best = { part, ...n, from };
  }
  if (!best) return null;
  const rel = sub(hit, best.q);
  const along = dot(rel, fwd);
  const behind = along < 0;
  switch (best.part) {
    case 'hand':
      return 'hand';
    case 'arm':
      // За запястьем (кость кисти — конец отрезка) — уже кисть.
      return best.from.endsWith('LowerArm') && best.t >= 0.999 ? 'hand' : 'arm';
    case 'shoulder':
      // Лопатки сзади — спина; ключицы и верх плеча — плечо.
      return along < -0.5 * best.d ? 'back' : 'shoulder';
    case 'lowerLeg':
      return 'leg';
    case 'neck':
      return behind ? 'nape' : 'neck';
    default:
      break;
  }
  const y = hit[1];
  const hips = bones.hips;
  const hipsY = hips?.[1] ?? -Infinity;
  if (best.part === 'torso' && y >= hipsY) {
    const neckY = neck?.[1];
    const shoulderY = avgY(bones, 'leftShoulder', 'rightShoulder') ?? avgY(bones, 'leftUpperArm', 'rightUpperArm') ?? bones.upperChest?.[1];
    if (neckY !== undefined && shoulderY !== undefined && y >= (shoulderY + neckY) / 2) return behind ? 'nape' : 'neck';
    const spineY = bones.spine?.[1] ?? hipsY;
    const chestY = bones.chest?.[1] ?? bones.upperChest?.[1];
    // Граница груди и живота — между `spine` и `chest`, ближе к `chest` (под грудью).
    const split = chestY !== undefined ? spineY + (chestY - spineY) * 0.75 : spineY;
    if (y >= split) return behind ? 'back' : 'chest';
    return behind ? 'lowerBack' : 'belly';
  }
  // Ниже бёдер (верх ног и низ таза).
  const knee = avgY(bones, 'leftLowerLeg', 'rightLowerLeg');
  const thighLen = knee !== undefined && hipsY > knee ? hipsY - knee : 0.4;
  if (knee !== undefined && y < knee + thighLen * 0.1) return 'leg';
  if (behind) return y >= hipsY - thighLen * 0.4 ? 'butt' : 'thigh';
  const l = bones.leftUpperLeg;
  const r = bones.rightUpperLeg;
  if (hips && l && r) {
    const side = flat(sub(l, r));
    const half = Math.hypot(l[0] - r[0], l[2] - r[2]) / 2;
    const lat = side ? Math.abs(dot(sub(hit, hips), side)) : 0;
    if (lat < half * 0.55 && y >= hipsY - thighLen * 0.35) return 'private';
  } else if (y >= hipsY - thighLen * 0.35) return 'private';
  return 'thigh';
}

/** Порог клика: короче и почти без сдвига. Поглаживание — путь по модели, повтор не чаще. */
export const TAP_MS = 450;
export const TAP_PX = 10;
export const STROKE_PX = 70;
export const STROKE_REPEAT_MS = 3500;

/**
 * Жест одного нажатия: `down` → `move`… → `up`. Клик — отпустил быстро и на месте; поглаживание —
 * провёл по модели (путь ≥ `STROKE_PX`), пока держит — повторяется раз в `STROKE_REPEAT_MS`.
 */
export class GestureTracker {
  /** `total` — весь сдвиг (для клика), `path` — путь по модели с прошлого поглаживания. */
  private press: { x: number; y: number; at: number; total: number; path: number; zone: TouchZone; strokedAt: number | null } | null = null;

  down(x: number, y: number, at: number, zone: TouchZone) {
    this.press = { x, y, at, total: 0, path: 0, zone, strokedAt: null };
  }

  get active(): boolean {
    return !!this.press;
  }

  /** Поглаживание (зона под пальцем сейчас) или ничего. Вне модели путь не копится. */
  move(x: number, y: number, at: number, zone: TouchZone | null): TouchZone | null {
    const p = this.press;
    if (!p) return null;
    const step = Math.hypot(x - p.x, y - p.y);
    p.x = x;
    p.y = y;
    p.total += step;
    if (!zone) return null;
    p.path += step;
    if (p.path < STROKE_PX) return null;
    if (p.strokedAt !== null && at - p.strokedAt < STROKE_REPEAT_MS) return null;
    p.strokedAt = at;
    p.zone = zone;
    p.path = 0;
    return zone;
  }

  /** Отпустил: клик (зона нажатия) или ничего (было поглаживание, сдвиг или долгое нажатие). */
  up(at: number): TouchZone | null {
    const p = this.press;
    this.press = null;
    if (!p || p.strokedAt !== null) return null;
    return at - p.at <= TAP_MS && p.total < TAP_PX ? p.zone : null;
  }

  /** Браузер забрал жест (прокрутка) — ничего. */
  cancel() {
    this.press = null;
  }

  /** Идёт поглаживание: зона или `null`. */
  get stroking(): TouchZone | null {
    return this.press?.strokedAt != null ? this.press.zone : null;
  }
}

/** «Хватит»: столько касаний за `SPAM_MS` — уже надоело. */
export const SPAM_COUNT = 5;
export const SPAM_MS = 8000;

export type TouchKind = 'pleasant' | 'rude' | 'enough';

/** Строка без повтора подряд: индекс, не равный прошлому (если вариантов больше одного). */
export function pickIndex(n: number, last: number | undefined, rnd: number): number {
  if (n <= 1) return 0;
  if (last === undefined || last < 0 || last >= n) return Math.min(n - 1, Math.floor(rnd * n));
  const i = Math.min(n - 2, Math.floor(rnd * (n - 1)));
  return i >= last ? i + 1 : i;
}

function lineKey(zone: TouchZone, gesture: Gesture, spam: boolean): TouchLineKey {
  if (spam) return 'enough';
  if (INTIMATE.includes(zone)) return zone as TouchLineKey;
  return `${zone}.${gesture}` as TouchLineKey;
}

/** Первое открытое по симпатии движение из списка (или без движения). */
export function openMotion(motions: readonly string[], level: number, levels: Levels): string | undefined {
  return motions.find((m) => motionOpen(m, level, levels));
}

export interface TouchResult {
  kind: TouchKind;
  key: TouchLineKey;
  reaction: Reaction;
}

/**
 * Реакции на касания: помнит недавние касания (спам → «хватит») и прошлую фразу каждой зоны
 * (без повторов подряд).
 */
export class TouchReactor {
  private recent: number[] = [];
  private lastLine = new Map<string, number>();

  constructor(private lines: Record<TouchLineKey, { low: TouchBeat; high: TouchBeat }> = TOUCH_LINES) {}

  react(zone: TouchZone, gesture: Gesture, level: number, levels: Levels, now: number, rnd = Math.random): TouchResult {
    this.recent = this.recent.filter((t) => now - t < SPAM_MS);
    this.recent.push(now);
    const spam = this.recent.length >= SPAM_COUNT;
    const key = lineKey(zone, gesture, spam);
    const tier = level >= TOUCH_WARM ? 'high' : 'low';
    const beat = this.lines[key][tier];
    const slot = `${key}.${tier}`;
    const i = pickIndex(beat.lines.length, this.lastLine.get(slot), rnd());
    this.lastLine.set(slot, i);
    const reaction: Reaction = { emotion: beat.emotion, say: beat.lines[i] };
    const motion = openMotion(beat.motions, level, levels);
    if (motion) reaction.motion = motion;
    return { kind: spam ? 'enough' : rudeTouch(zone, level) ? 'rude' : 'pleasant', key, reaction };
  }
}
