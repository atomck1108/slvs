export type Bone =
  | 'hips' | 'spine' | 'chest' | 'upperChest' | 'neck' | 'head'
  | 'leftShoulder' | 'rightShoulder'
  | 'leftUpperArm' | 'rightUpperArm' | 'leftLowerArm' | 'rightLowerArm' | 'leftHand' | 'rightHand'
  | 'leftUpperLeg' | 'rightUpperLeg' | 'leftLowerLeg' | 'rightLowerLeg' | 'leftFoot' | 'rightFoot';
export type Euler3 = [number, number, number];
export interface Pose {
  bones: Partial<Record<Bone, Euler3>>;
  /** Сдвиг бёдер по высоте, м: + прыжок, − присела или села. */
  lift?: number;
  /**
   * Опуститься к полу: доля высоты бёдер в покое, 0…1 (модели разного роста). Встала на колени —
   * ~0,7, легла на живот — ~0,85. Камера опускается следом, как при `sit`.
   */
  sink?: number;
  /**
   * Спиной к хозяину, 0…1: тело доворачивается до 180° от него, как бы ни стояло до позы (поворот
   * всем телом, `facing.ts`); поворот бёдер в позе — поверх. Оглядывание сцены при этом молчит:
   * через плечо смотрит сама поза.
   */
  away?: number;
  /**
   * Поворот всей модели вокруг вертикали, рад, поверх поворота тела: лёжа и на четвереньках —
   * вполоборота к хозяину, чтобы был виден силуэт (в Эйлере бёдер наклон внешний и так не повернуть).
   */
  yaw?: number;
  /** Выражения лица поверх эмоции (`blink`, `blinkLeft`, `aa`, `ou`…), 0…1. */
  face?: Record<string, number>;
}

/** Встроенные движения (то же — `BUILTIN_MOTIONS` в `companion.rs`; пороги симпатии — в `affection.rs`). */
export const BUILTIN_MOTIONS = [
  'wave', 'nod', 'shake', 'bow', 'cheer', 'think', 'shy', 'stretch', 'dance', 'heart',
  'sit', 'jump', 'clap', 'salute', 'peace', 'wink', 'kiss', 'shrug', 'facepalm', 'yawn', 'spin', 'point', 'hug', 'stomp', 'sleep', 'tummy',
  'yes', 'paws', 'pose', 'hairflip', 'dreamy', 'pounce', 'beckon', 'sway', 'glance', 'lean', 'arch', 'party',
  // Соблазнительные (симпатия 80–100): пин-ап, одетая, дразнит хозяина.
  'fingerbite', 'pout', 'swirl', 'twirl', 'flaunt', 'caress', 'lure', 'lounge', 'kneel', 'recline',
  'lookback', 'hippop', 'bend', 'prone', 'prowl', 'shimmy', 'purr', 'bodyroll', 'wiggle', 'crawl',
] as const;
export type BuiltinMotion = (typeof BUILTIN_MOTIONS)[number];

export function isBuiltin(name: string): name is BuiltinMotion {
  return (BUILTIN_MOTIONS as readonly string[]).includes(name);
}

/** Позы с удержанием: держатся, пока не придёт другое движение (или до конца `DURATION`). */
export const HOLD: ReadonlySet<BuiltinMotion> = new Set<BuiltinMotion>(['sit', 'sleep', 'lounge', 'kneel', 'recline', 'prone', 'prowl']);

/** Вход и выход позы с удержанием, с (по умолчанию 0,7): лечь или встать на колени — не рывком. */
export const FADE: Partial<Record<BuiltinMotion, number>> = { lounge: 1.0, kneel: 1.2, recline: 1.5, prone: 1.5, prowl: 1.4 };

/** Длительность движения, с. */
export const DURATION: Record<BuiltinMotion, number> = {
  wave: 2.6, nod: 1.4, shake: 1.5, bow: 2.2, cheer: 2.0, think: 3.2, shy: 2.8, stretch: 3.0, dance: 6.4, heart: 2.8,
  sit: 90, jump: 1.6, clap: 2.4, salute: 2.4, peace: 2.6, wink: 1.6, kiss: 2.2, shrug: 1.8, facepalm: 2.8, yawn: 3.2,
  spin: 2.0, point: 2.4, hug: 3.0, stomp: 2.0, sleep: 90, tummy: 3.4,
  yes: 1.8, paws: 2.6, pose: 3.2, hairflip: 2.4, dreamy: 3.6, pounce: 1.9, beckon: 2.8, sway: 3.6, glance: 3.2, lean: 3.6, arch: 3.4,
  party: 6.4,
  fingerbite: 3.6, pout: 3.0, swirl: 4.8, twirl: 3.6, flaunt: 4.0, caress: 4.2, lure: 3.4, lounge: 90,
  kneel: 90, recline: 90, lookback: 3.8, hippop: 3.4, bend: 4.2, prone: 90, prowl: 90, shimmy: 3.0,
  purr: 4.8, bodyroll: 4.0, wiggle: 3.4, crawl: 6.0,
};
