import type { Pose } from './types.ts';

export const ARM_DOWN = 1.2;
export const TAU = Math.PI * 2;

export const clamp01 = (x: number) => Math.min(1, Math.max(0, x));
export const smooth = (x: number) => {
  const c = clamp01(x);
  return c * c * (3 - 2 * c);
};
/** Доля отрезка [a, b] для `p`, 0…1. */
export const seg = (p: number, a: number, b: number) => clamp01((p - a) / (b - a));
/** Горб 0 → 1 → 0 на 0…1. */
export const bump = (x: number) => (x <= 0 || x >= 1 ? 0 : Math.sin(Math.PI * x));
export const wobble = (p: number, times: number) => Math.sin(p * TAU * times);
/** Угол в (−π, π]: полный оборот — снова 0 (кружение не раскручивается назад). */
export const wrap = (a: number) => {
  const r = ((a % TAU) + TAU) % TAU;
  return r > Math.PI ? r - TAU : r;
};

/** Руки вдоль тела (база для поз, где руки не заняты). */
export function armsDown(): Pose['bones'] {
  return {
    leftUpperArm: [0.05, 0, -ARM_DOWN],
    rightUpperArm: [0.05, 0, ARM_DOWN],
    leftLowerArm: [0, -0.18, 0],
    rightLowerArm: [0, 0.18, 0],
  };
}

/**
 * Руки на бёдрах, доля `k` 0…1 от рук вниз: локти в стороны, предплечья сгибаются вниз к талии
 * во фронтальной плоскости (не назад — в профиль локоть не выворачивается).
 */
export function handsOnHips(k = 1): Pose['bones'] {
  return { ...handOnHip('left', k), ...handOnHip('right', k) };
}

export function handOnHip(side: 'left' | 'right', k = 1): Pose['bones'] {
  const m = side === 'left' ? 1 : -1;
  return {
    [`${side}UpperArm`]: [0.15 * k, 0, m * (-ARM_DOWN + 0.4 * k)],
    [`${side}LowerArm`]: [0, m * (-0.18 - 0.1 * k), m * -1.75 * k],
    [`${side}Hand`]: [0, 0, m * 0.25 * k],
  };
}

/** Руки за головой, доля `k`: локти в стороны и чуть назад, ладони на затылке. */
export function handsBehindHead(side: 'left' | 'right' | 'both', k = 1): Pose['bones'] {
  if (side === 'both') return { ...handsBehindHead('left', k), ...handsBehindHead('right', k) };
  const m = side === 'left' ? 1 : -1;
  return {
    [`${side}UpperArm`]: [-0.15 * k, 0, m * (-ARM_DOWN + 2.0 * k)],
    [`${side}LowerArm`]: [0, m * (-0.18 + 2.78 * k), m * 0.6 * k],
    [`${side}Hand`]: [0, 0, m * 0.2 * k],
  };
}

/** Колени на полу, бёдра вертикально (на четвереньках): бёдра таза наклонены на `pitch` рад. */
export function allFoursLegs(pitch: number, spread = 0.12): Pose['bones'] {
  return {
    leftUpperLeg: [-pitch, 0, spread],
    rightUpperLeg: [-pitch, 0, -spread],
    leftLowerLeg: [1.57, 0, 0],
    rightLowerLeg: [1.57, 0, 0],
    leftFoot: [0.5, 0, 0],
    rightFoot: [0.5, 0, 0],
  };
}

/** Вход 0 → 1 за долю `a` и выход 1 → 0 с доли `b` движения. */
export const inOut = (p: number, a = 0.18, b = 0.85) => smooth(seg(p, 0, a)) * (1 - smooth(seg(p, b, 1)));
