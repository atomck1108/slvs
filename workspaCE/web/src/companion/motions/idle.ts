import type { Pose } from './types.ts';
import { ARM_DOWN, TAU, smooth, bump, wobble } from './math.ts';
import { blendPose } from './blend.ts';

/**
 * Поза покоя в момент `t` (с): руки вниз, дыхание грудью, лёгкое покачивание корпусом и головой.
 * `busy` — «занята» (агенты работают): по кругу печатает, ждёт со скрещёнными руками и
 * покачивается с руками за спиной (`busyPose`).
 */
export function idlePose(t: number, busy = false): Pose {
  const breath = Math.sin(t * 1.7);
  const sway = Math.sin(t * 0.55);
  const sway2 = Math.sin(t * 0.37 + 1.3);
  // Переминается с ноги на ногу: медленный перенос веса.
  const shift = Math.sin(t * 0.23);
  const bones: Pose['bones'] = {
    hips: [0, 0.02 * sway2, 0.03 * shift],
    spine: [0.02 * breath, 0.04 * sway, 0.015 * sway2 - 0.02 * shift],
    chest: [0.025 * breath, 0.02 * sway, 0],
    neck: [0, -0.02 * sway, 0],
    head: [0.02 * Math.sin(t * 0.8), 0.08 * sway2, 0.03 * Math.sin(t * 0.45)],
    leftShoulder: [0, 0, -0.03 * breath],
    rightShoulder: [0, 0, 0.03 * breath],
    leftUpperArm: [0.05, 0, -ARM_DOWN + 0.03 * breath],
    rightUpperArm: [0.05, 0, ARM_DOWN - 0.03 * breath],
    leftLowerArm: [0, -0.18, 0],
    rightLowerArm: [0, 0.18, 0],
    leftHand: [0, 0, -0.1],
    rightHand: [0, 0, 0.1],
    leftUpperLeg: [0, 0, -0.03 * shift],
    rightUpperLeg: [0, 0, -0.03 * shift],
    leftLowerLeg: [0.06 * Math.max(0, -shift), 0, 0],
    rightLowerLeg: [0.06 * Math.max(0, shift), 0, 0],
  };
  if (!busy) return { bones };
  return blendPose({ bones }, busyPose(t), 1);
}

/** Сколько длится одна поза «занята», с; переход — последние `BUSY_FADE` с. */
const BUSY_PHASE = 18;
const BUSY_FADE = 1.5;

/** «Занята», вариант `k`: 0 — печатает, 1 — скрестила руки и постукивает ножкой, 2 — руки за спиной, покачивается. */
export function busyVariant(k: number, t: number): Pose {
  const sway = Math.sin(t * 0.9);
  switch (k % 3) {
    case 0: {
      const tap = Math.sin(t * 9) * 0.06;
      return {
        bones: {
          head: [0.14, 0.06 * Math.sin(t * 0.5), 0.08 * Math.sin(t * 0.45)],
          leftUpperArm: [0.35, 0, -1.05],
          rightUpperArm: [0.35, 0, 1.05],
          leftLowerArm: [0, -1.1, 0],
          rightLowerArm: [0, 1.1, 0],
          leftHand: [tap, 0, 0],
          rightHand: [-tap, 0, 0],
        },
      };
    }
    case 1: {
      const tap = Math.max(0, Math.sin(t * 5.5));
      return {
        bones: {
          head: [0.04, -0.1, 0.05 * sway],
          leftUpperArm: [0, -0.75, -1.15],
          rightUpperArm: [0, 0.75, 1.15],
          leftLowerArm: [0, -1.9, 0.15],
          rightLowerArm: [0, 1.9, -0.15],
          rightUpperLeg: [-0.08 * tap, 0, 0],
          rightFoot: [-0.25 * tap, 0, 0],
        },
      };
    }
    default:
      return {
        bones: {
          hips: [0, 0.05 * sway, 0],
          spine: [-0.03, -0.04 * sway, 0.03 * sway],
          head: [-0.04, 0.12 * sway, 0.06 * sway],
          leftUpperArm: [-0.45, 0, -1.2],
          rightUpperArm: [-0.45, 0, 1.2],
          leftLowerArm: [0, 0.9, 0],
          rightLowerArm: [0, -0.9, 0],
          leftUpperLeg: [0, 0, 0.03 * sway],
          rightUpperLeg: [0, 0, 0.03 * sway],
        },
      };
  }
}

/** Поза «занята» в момент `t`: варианты сменяются каждые `BUSY_PHASE` с, с плавным переходом. */
export function busyPose(t: number): Pose {
  const k = Math.floor(t / BUSY_PHASE);
  const into = t - k * BUSY_PHASE;
  const cur = busyVariant(k, t);
  const w = smooth((into - (BUSY_PHASE - BUSY_FADE)) / BUSY_FADE);
  return w > 0 ? blendPose(cur, busyVariant(k + 1, t), w) : cur;
}

/** Мелкие «живые» движения в покое (не теги): сменяют друг друга сами. */
export const FIDGETS = ['look', 'hair', 'shift', 'stretchy', 'hum', 'tilt', 'rock', 'peek'] as const;
export type Fidget = (typeof FIDGETS)[number];
export const FIDGET_DURATION: Record<Fidget, number> = { look: 3.2, hair: 2.6, shift: 3.0, stretchy: 2.6, hum: 3.4, tilt: 2.4, rock: 2.8, peek: 3.0 };

/** Следующая мелочь через 6–14 с (`r` — случайное 0…1). */
export function nextFidget(r: number): number {
  return 6 + r * 8;
}

export function fidgetPose(name: Fidget, p: number): Pose {
  switch (name) {
    case 'look': {
      // Смотрит по сторонам: влево, вправо, обратно.
      const y = 0.45 * Math.sin(p * TAU);
      return { bones: { head: [0.02, y, 0.04 * Math.sin(p * TAU)], neck: [0, 0.3 * y, 0], spine: [0, 0.15 * y, 0] } };
    }
    case 'hair':
      // Поправляет волосы правой рукой у виска.
      return {
        bones: {
          rightUpperArm: [0, 0.35, -0.3],
          rightLowerArm: [0, 2.0, -0.6 + 0.12 * wobble(p, 2)],
          rightHand: [0, 0, 0.3],
          head: [0, 0.12, -0.14],
        },
      };
    case 'shift':
      // Переносит вес на другую ногу.
      return {
        bones: {
          hips: [0, 0, -0.07],
          spine: [0, 0, 0.06],
          head: [0, 0, 0.05],
          leftLowerLeg: [0.2, 0, 0],
          leftUpperLeg: [-0.08, 0, 0.04],
          rightUpperLeg: [0, 0, 0.05],
        },
        lift: -0.01,
      };
    case 'stretchy':
      // Разминает шею и плечи.
      return {
        bones: {
          head: [0, 0, 0.3 * wobble(p, 1)],
          neck: [0, 0, 0.1 * wobble(p, 1)],
          leftShoulder: [0, 0, 0.12 * Math.max(0, wobble(p, 2))],
          rightShoulder: [0, 0, -0.12 * Math.max(0, wobble(p, 2))],
        },
      };
    case 'hum':
      // Покачивается, будто напевает.
      return {
        bones: {
          hips: [0, 0.08 * wobble(p, 3), 0],
          spine: [0, -0.06 * wobble(p, 3), 0.04 * wobble(p, 3)],
          head: [-0.04, 0.08 * wobble(p, 3), 0.1 * wobble(p, 3)],
          leftLowerArm: [0, -0.3, 0],
          rightLowerArm: [0, 0.3, 0],
        },
        face: { relaxed: 0.5 },
      };
    case 'tilt':
      // Склоняет голову набок с улыбкой — «м?».
      return { bones: { head: [0.04, -0.06, 0.28 * bump(p)], neck: [0, 0, 0.08 * bump(p)], spine: [0, 0, 0.03 * bump(p)] }, face: { happy: 0.45 * bump(p) } };
    case 'rock': {
      // Покачивается с пятки на носок, руки за спиной.
      const r = Math.max(0, wobble(p, 2));
      return {
        bones: {
          leftUpperArm: [-0.45, 0, -1.2],
          rightUpperArm: [-0.45, 0, 1.2],
          leftLowerArm: [0, 0.9, 0],
          rightLowerArm: [0, -0.9, 0],
          leftFoot: [0.3 * r, 0, 0],
          rightFoot: [0.3 * r, 0, 0],
          spine: [-0.04 * r, 0, 0],
          head: [-0.05 * r, 0, 0.06 * wobble(p, 1)],
        },
        lift: 0.025 * r,
      };
    }
    case 'peek':
      // Наклоняется вбок и заглядывает в экран.
      return {
        bones: {
          hips: [0, 0, 0.06 * bump(p)],
          spine: [0.05 * bump(p), 0, -0.18 * bump(p)],
          chest: [0, 0, -0.08 * bump(p)],
          head: [-0.04 * bump(p), 0, 0.2 * bump(p)],
          leftUpperArm: [0, 0, -ARM_DOWN + 0.1 * bump(p)],
        },
        face: { surprised: 0.3 * bump(p), happy: 0.3 * bump(p) },
      };
  }
}

/** Как тело следует эмоции (поверх покоя, вес — у сцены); `neutral` — ничего. */
export function moodPose(mood: string, t: number): Pose | null {
  switch (mood) {
    case 'sad':
      return {
        bones: {
          head: [0.22, 0.04 * Math.sin(t * 0.4), 0.06],
          neck: [0.08, 0, 0],
          spine: [0.1, 0, 0],
          chest: [0.06, 0, 0],
          leftShoulder: [0, 0, -0.12],
          rightShoulder: [0, 0, 0.12],
        },
      };
    case 'happy': {
      const b = Math.abs(Math.sin(t * 3.2));
      return {
        bones: { head: [-0.06, 0, 0.08 * Math.sin(t * 1.6)], spine: [-0.04, 0.05 * Math.sin(t * 1.6), 0], chest: [-0.03, 0, 0] },
        lift: 0.012 * b,
      };
    }
    case 'angry':
      // Руки в боки, подбородок вниз.
      return {
        bones: {
          head: [0.08, 0, 0],
          chest: [0.04, 0, 0],
          leftUpperArm: [0, 0.35, -0.95],
          rightUpperArm: [0, -0.35, 0.95],
          leftLowerArm: [0, 1.4, 0],
          rightLowerArm: [0, -1.4, 0],
          leftHand: [0, 0, 0.4],
          rightHand: [0, 0, -0.4],
        },
      };
    case 'surprised':
      return { bones: { head: [-0.12, 0, 0], spine: [-0.06, 0, 0], leftUpperArm: [0.1, -0.25, -0.95], rightUpperArm: [0.1, 0.25, 0.95], leftLowerArm: [0, -0.9, 0], rightLowerArm: [0, 0.9, 0] } };
    default:
      return null;
  }
}

/** Жесты руками во время речи: мягкие, правая и левая по очереди. */
export function talkPose(t: number): Pose {
  const a = Math.sin(t * 2.1);
  const b = Math.sin(t * 1.3 + 1.1);
  const r = Math.max(0, a);
  const l = Math.max(0, b);
  return {
    bones: {
      rightUpperArm: [0.05, 0.25 * r, ARM_DOWN - 0.25 * r],
      rightLowerArm: [0, 0.2 + 1.0 * r, 0],
      rightHand: [0, 0, 0.1 + 0.25 * r],
      leftUpperArm: [0.05, -0.2 * l, -ARM_DOWN + 0.2 * l],
      leftLowerArm: [0, -0.2 - 0.8 * l, 0],
      head: [0.03 * Math.sin(t * 2.7), 0.05 * Math.sin(t * 1.1), 0.04 * Math.sin(t * 1.7)],
    },
  };
}
