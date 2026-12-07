import type { Pose, BuiltinMotion } from './types.ts';
import { ARM_DOWN, TAU, smooth, seg, bump, wobble, handsOnHips, handOnHip, handsBehindHead, allFoursLegs, inOut } from './math.ts';
import { blendPose } from './blend.ts';

/** Соблазнительные позы, вторая часть: оглядывание, изгибы, ползание. Возвращает `null`, если движение не из этой группы. */
export function teasingPose(name: BuiltinMotion, p: number, t: number): Pose | null {
  switch (name) {
    case 'lookback': {
      // Встала спиной, руки на бёдрах, медленно оглядывается через плечо и подмигивает.
      const on = inOut(p, 0.22, 0.85);
      const look = smooth(seg(p, 0.25, 0.5)) * (1 - smooth(seg(p, 0.8, 0.95)));
      const wink = bump(seg(p, 0.52, 0.74));
      return {
        bones: {
          leftUpperArm: [0.1 * on, 0, -ARM_DOWN - 0.08 * on],
          leftLowerArm: [0, -0.18 - 0.2 * on, 0],
          ...handOnHip('right', on),
          hips: [0, -0.35 * on, -0.1 * on],
          spine: [-0.06 * on, -0.2 * look, 0.08 * on],
          chest: [-0.04 * on, -0.2 * look, 0],
          neck: [0, -0.5 * look, 0],
          head: [0.08 * look, -0.7 * look, -0.12 * look],
          rightUpperLeg: [-0.12 * on, 0, -0.05 * on],
          rightLowerLeg: [0.35 * on, 0, 0],
          rightFoot: [-0.2 * on, 0, 0],
        },
        away: on,
        face: { happy: 0.35 * look, relaxed: 0.3 * on, blinkLeft: wink, blink: 0.2 * look },
      };
    }
    case 'hippop': {
      // Спиной к хозяину: руки на бёдрах, бедро резко вбок на каждую долю, оглядывается с улыбкой.
      const on = inOut(p, 0.18, 0.88);
      const pop = wobble(p, 3);
      const k = Math.sign(pop) * Math.pow(Math.abs(pop), 0.5) * on;
      return {
        bones: {
          ...handsOnHips(on),
          hips: [0, -0.3 * on, 0.16 * k],
          spine: [-0.04 * on, -0.12 * on, -0.16 * k],
          chest: [-0.04 * on, -0.12 * on, -0.04 * k],
          neck: [0, -0.5 * on, 0],
          head: [0.06 * on, -0.75 * on, 0.1 * k],
          leftUpperLeg: [0, 0, -0.1 * k],
          rightUpperLeg: [0, 0, -0.1 * k],
          leftLowerLeg: [0.3 * Math.max(0, -k), 0, 0],
          rightLowerLeg: [0.3 * Math.max(0, k), 0, 0],
        },
        away: on,
        face: { happy: 0.55 * on, blink: 0.15 * on },
      };
    }
    case 'bend': {
      // Спиной к хозяину наклоняется вперёд, ладони на коленях, оглядывается через плечо и подмигивает.
      const on = inOut(p, 0.22, 0.85);
      const look = smooth(seg(p, 0.3, 0.5)) * (1 - smooth(seg(p, 0.8, 0.95)));
      const wink = bump(seg(p, 0.55, 0.75));
      const sw = wobble(p, 2) * look;
      return {
        bones: {
          hips: [0.75 * on, -0.25 * on, 0.06 * sw],
          spine: [0.3 * on, 0, 0],
          chest: [0.12 * on, -0.1 * look, 0],
          neck: [-0.1 * on, -0.5 * look, -0.1 * look],
          head: [-0.25 * on + 0.15 * look, -0.8 * look, -0.3 * look],
          leftUpperLeg: [-0.8 * on, 0, 0.06 * on],
          rightUpperLeg: [-0.8 * on, 0, -0.06 * on],
          leftLowerLeg: [0.35 * on, 0, 0],
          rightLowerLeg: [0.35 * on, 0, 0],
          leftFoot: [0.1 * on, 0, 0],
          rightFoot: [0.1 * on, 0, 0],
          leftUpperArm: [-0.6 * on, 0, -ARM_DOWN - 0.12 * on],
          rightUpperArm: [-0.6 * on, 0, ARM_DOWN + 0.12 * on],
          leftLowerArm: [0, -0.18 + 0.1 * on, 0],
          rightLowerArm: [0, 0.18 - 0.1 * on, 0],
        },
        sink: 0.08 * on,
        away: on,
        // Вполоборота спиной: сзади голова ниже попки и лица не видно, сбоку — видно и изгиб.
        yaw: -1.0 * on,
        face: { happy: 0.45 * look, blinkLeft: wink, relaxed: 0.3 * on },
      };
    }
    case 'prone': {
      // Лежит на животе лицом к хозяину, подбородок на ладонях, болтает ножками.
      const kick = Math.sin(t * 2.4);
      return {
        bones: {
          hips: [1.5, 0, 0.03 * Math.sin(t * 0.6)],
          spine: [-0.38, 0, 0],
          chest: [-0.32, 0, 0],
          neck: [-0.3, 0, 0],
          head: [-0.32 + 0.04 * Math.sin(t * 0.5), 0.06 * Math.sin(t * 0.4), 0.14 * Math.sin(t * 0.3)],
          leftUpperArm: [-0.9, 0.15, -1.3],
          rightUpperArm: [-0.9, -0.15, 1.3],
          leftLowerArm: [0, -2.35, 0.2],
          rightLowerArm: [0, 2.35, -0.2],
          leftHand: [0, 0, -0.4],
          rightHand: [0, 0, 0.4],
          leftUpperLeg: [0, 0, 0.08],
          rightUpperLeg: [0, 0, -0.08],
          leftLowerLeg: [1.35 + 0.45 * kick, 0, 0],
          rightLowerLeg: [1.35 - 0.45 * kick, 0, 0],
          leftFoot: [0.4, 0, 0],
          rightFoot: [0.4, 0, 0],
        },
        sink: 0.85,
        yaw: 0.55,
        face: { happy: 0.5, blink: 0.2, relaxed: 0.25 },
      };
    }
    case 'prowl': {
      // На четвереньках по-кошачьи: грудь к полу на локтях, спина прогнута, попка вверх и виляет.
      const wag = Math.sin(t * 1.6);
      return {
        bones: {
          hips: [1.85, 0.06 * wag, 0.08 * wag],
          spine: [-0.18, -0.04 * wag, -0.06 * wag],
          chest: [-0.2, 0, 0],
          neck: [-0.55, 0, 0],
          head: [-0.6 + 0.04 * Math.sin(t * 0.5), 0.08 * Math.sin(t * 0.37), 0.14 * Math.sin(t * 0.3)],
          ...allFoursLegs(1.85, 0.14),
          leftUpperArm: [0, -1.45, -0.2],
          rightUpperArm: [0, 1.45, 0.2],
          leftLowerArm: [0, 0, 1.45],
          rightLowerArm: [0, 0, -1.45],
          leftHand: [0, 0, 0.2],
          rightHand: [0, 0, -0.2],
        },
        sink: 0.5,
        yaw: 0.75,
        face: { happy: 0.4, blink: 0.35, relaxed: 0.3 },
      };
    }
    case 'shimmy': {
      // Подалась к экрану, руки на коленях, быстро поводит плечами, хихикает.
      const on = inOut(p, 0.15, 0.85);
      const sh = wobble(p, 7) * on;
      return {
        bones: {
          hips: [0.3 * on, 0, 0],
          spine: [0.28 * on, 0.08 * sh, 0],
          chest: [0.08 * on, 0.18 * sh, 0.04 * sh],
          neck: [-0.18 * on, -0.1 * sh, 0],
          head: [-0.3 * on, -0.06 * sh, 0.1 * Math.sin(p * TAU) * on],
          leftShoulder: [0, 0.1 * sh, 0.06 * sh],
          rightShoulder: [0, 0.1 * sh, 0.06 * sh],
          leftUpperLeg: [-0.42 * on, 0, 0],
          rightUpperLeg: [-0.42 * on, 0, 0],
          leftLowerLeg: [0.32 * on, 0, 0],
          rightLowerLeg: [0.32 * on, 0, 0],
          leftFoot: [-0.12 * on, 0, 0],
          rightFoot: [-0.12 * on, 0, 0],
          leftUpperArm: [0.05, -0.5 * on, -ARM_DOWN + 0.05 * on],
          rightUpperArm: [0.05, 0.5 * on, ARM_DOWN - 0.05 * on],
          leftLowerArm: [0, -0.18 - 0.15 * on, 0],
          rightLowerArm: [0, 0.18 + 0.15 * on, 0],
        },
        lift: -0.03 * on,
        face: { happy: 0.7 * on, aa: 0.3 * Math.abs(sh), blink: 0.2 * on },
      };
    }
    case 'purr': {
      // Опустилась на колени, ладони скользят по бокам вверх в волосы, голова назад, мурлычет.
      const on = inOut(p, 0.16, 0.86);
      const up = smooth(seg(p, 0.2, 0.62));
      const sw = wobble(p, 1.5) * on;
      return {
        bones: {
          hips: [-0.1 * on, 0.05 * sw, 0.06 * sw],
          spine: [-0.12 * on * up, 0, -0.05 * sw],
          chest: [-0.1 * on * up, 0, 0],
          neck: [-0.08 * on * up, 0, 0],
          head: [-0.2 * on * up, 0.08 * sw, 0.15 * on],
          leftUpperLeg: [-0.1 * on, 0, 0.2 * on],
          rightUpperLeg: [-0.1 * on, 0, -0.2 * on],
          leftLowerLeg: [1.6 * on, 0, 0],
          rightLowerLeg: [1.6 * on, 0, 0],
          leftFoot: [0.5 * on, 0, 0],
          rightFoot: [0.5 * on, 0, 0],
          // Ладони от талии по бокам вверх, в волосы на затылке.
          ...blendPose({ bones: handsOnHips(on) }, { bones: handsBehindHead('both', on) }, up).bones,
        },
        sink: 0.5 * on,
        face: { blink: 0.75 * on * up + 0.3 * on * (1 - up), relaxed: 0.55 * on, ou: 0.3 * on * up },
      };
    }
    case 'bodyroll': {
      // Волна телом сверху вниз — грудь, талия, бёдра, колени, руки скользят над головой.
      const on = inOut(p, 0.15, 0.88);
      const ph = p * TAU * 2.5;
      const w = (d: number) => Math.sin(ph - d) * on;
      return {
        bones: {
          leftUpperArm: [0.15 * on, 0.1 * on, -ARM_DOWN + 2.5 * on],
          rightUpperArm: [0.15 * on, -0.1 * on, ARM_DOWN - 2.5 * on],
          leftLowerArm: [0, 0.3 * on, (1.1 + 0.3 * w(0)) * on],
          rightLowerArm: [0, -0.3 * on, (-1.1 - 0.3 * w(0)) * on],
          head: [0.12 * w(-0.4), 0, 0.08 * on],
          neck: [0.06 * w(-0.2), 0, 0],
          chest: [-0.14 * w(0), 0, 0],
          spine: [-0.1 * w(0.8), 0, 0],
          hips: [0.14 * w(1.6), 0, 0],
          leftUpperLeg: [-0.18 * Math.max(0, w(2.4)) - 0.14 * w(1.6), 0, 0],
          rightUpperLeg: [-0.18 * Math.max(0, w(2.4)) - 0.14 * w(1.6), 0, 0],
          leftLowerLeg: [0.35 * Math.max(0, w(2.4)), 0, 0],
          rightLowerLeg: [0.35 * Math.max(0, w(2.4)), 0, 0],
        },
        lift: -0.025 * Math.max(0, w(2.4)),
        face: { relaxed: 0.55 * on, blink: 0.45 * on, aa: 0.15 * on },
      };
    }
    case 'wiggle': {
      // Спиной к хозяину, чуть наклонилась, ладони на бёдрах, быстро виляет попкой, оглядывается.
      const on = inOut(p, 0.18, 0.86);
      const wig = wobble(p, 6) * on;
      return {
        bones: {
          hips: [0.38 * on, -0.25 * on + 0.08 * wig, 0.16 * wig],
          spine: [0.12 * on, -0.1 * on, -0.14 * wig],
          chest: [0.02 * on, -0.12 * on, -0.04 * wig],
          neck: [-0.08 * on, -0.5 * on, 0],
          head: [-0.1 * on, -0.75 * on, 0.06 * wig],
          leftUpperLeg: [-0.42 * on, 0, -0.1 * wig],
          rightUpperLeg: [-0.42 * on, 0, -0.1 * wig],
          leftLowerLeg: [0.25 * on + 0.2 * Math.max(0, -wig), 0, 0],
          rightLowerLeg: [0.25 * on + 0.2 * Math.max(0, wig), 0, 0],
          ...handsOnHips(on),
        },
        sink: 0.03 * on,
        away: on,
        face: { happy: 0.65 * on, blinkLeft: 0.9 * bump(seg(p, 0.45, 0.65)) },
      };
    }
    case 'crawl': {
      // На четвереньках крадётся к хозяину: лапки и колени по очереди, плечи перекатываются.
      const on = inOut(p, 0.16, 0.86);
      const step = wobble(p, 4) * on;
      return {
        bones: {
          hips: [1.5 * on, 0.06 * step, 0.08 * step],
          spine: [-0.05 * on, -0.06 * step, -0.08 * step],
          chest: [-0.1 * on, -0.06 * step, 0],
          neck: [-0.5 * on, 0, 0],
          head: [-0.55 * on, 0.05 * step, 0.08 * step],
          leftUpperLeg: [-1.5 * on - 0.2 * step, 0, 0.1 * on],
          rightUpperLeg: [-1.5 * on + 0.2 * step, 0, -0.1 * on],
          leftLowerLeg: [1.57 * on, 0, 0],
          rightLowerLeg: [1.57 * on, 0, 0],
          leftFoot: [0.5 * on, 0, 0],
          rightFoot: [0.5 * on, 0, 0],
          leftUpperArm: [0.2 * step, -1.35 * on, -ARM_DOWN + 0.85 * on],
          rightUpperArm: [-0.2 * step, 1.35 * on, ARM_DOWN - 0.85 * on],
          leftLowerArm: [0, -0.18 * (1 - on), 0.25 * on],
          rightLowerArm: [0, 0.18 * (1 - on), -0.25 * on],
        },
        sink: 0.5 * on,
        yaw: 0.5 * on,
        face: { relaxed: 0.45 * on, blink: 0.38 * on, happy: 0.3 * on, ih: 0.2 * on },
      };
    }
    default:
      return null;
  }
}
