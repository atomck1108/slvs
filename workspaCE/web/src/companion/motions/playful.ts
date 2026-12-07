import type { Pose, BuiltinMotion } from './types.ts';
import { ARM_DOWN, smooth, seg, bump, wobble, inOut } from './math.ts';

/** Движения «pose»…«party»: поза, взмах волос, мечтательность, прыжок, манящий жест, вечеринка. Возвращает `null`, если движение не из этой группы. */
export function playfulPose(name: BuiltinMotion, p: number): Pose | null {
  switch (name) {
    case 'pose': {
      // Кокетливая стойка: левая рука на бедре, вес на одну ногу, бедро вбок, голова набок.
      const s = 0.04 * wobble(p, 1.5);
      return {
        bones: {
          hips: [0, 0.18, -0.1 + s],
          spine: [-0.03, -0.1, 0.1 - s],
          chest: [-0.04, -0.06, 0.04],
          head: [0.06, -0.08, 0.18],
          leftUpperArm: [0, 0.35, -0.95],
          leftLowerArm: [0, 1.4, 0],
          leftHand: [0, 0, 0.4],
          rightUpperArm: [0.05, 0.1, ARM_DOWN - 0.1],
          rightLowerArm: [0, 0.3, 0],
          leftUpperLeg: [0, 0, 0.08],
          rightUpperLeg: [-0.12, 0, 0.04],
          rightLowerLeg: [0.3, 0, 0],
          rightFoot: [-0.15, 0, 0],
        },
        face: { happy: 0.45, blink: 0.15 },
      };
    }
    case 'hairflip': {
      // Откидывает волосы: рука к виску → широкий мах назад, голова вскинута, гордо щурится.
      const raise = inOut(p, 0.35, 0.8);
      const flip = bump(seg(p, 0.35, 0.8));
      return {
        bones: {
          rightUpperArm: [-0.2 * flip, 0.35 - 0.5 * flip, ARM_DOWN - 1.5 * raise - 0.5 * flip],
          rightLowerArm: [0, 0.2 + 1.8 * raise - 0.9 * flip, -0.6 * raise],
          rightHand: [0, 0, 0.3],
          head: [0.05 - 0.22 * flip, 0.12 + 0.18 * flip, -0.14 - 0.12 * flip],
          neck: [-0.06 * flip, 0.06 * flip, 0],
          chest: [-0.05 * flip, 0, 0],
          hips: [0, 0.1 * flip, 0],
        },
        face: { relaxed: 0.5 * raise, blink: 0.35 * flip, happy: 0.3 * flip },
      };
    }
    case 'dreamy': {
      // Щёчки в ладонях, мечтательно покачивается, глаза прикрыты.
      const sw = wobble(p, 1.5);
      return {
        bones: {
          leftUpperArm: [0, -0.5, -0.6],
          rightUpperArm: [0, 0.5, 0.6],
          leftLowerArm: [0, -2.6, 0.5],
          rightLowerArm: [0, 2.6, -0.5],
          leftHand: [0, 0, -0.3],
          rightHand: [0, 0, 0.3],
          head: [0.1, 0, 0.16 * sw],
          neck: [0, 0, 0.05 * sw],
          spine: [0.04, 0.05 * sw, 0.04 * sw],
          hips: [0, -0.06 * sw, 0],
          rightUpperLeg: [-0.06, 0, 0],
          rightLowerLeg: [0.22 + 0.08 * sw, 0, 0],
        },
        face: { relaxed: 0.6, happy: 0.35, blink: 0.3 },
      };
    }
    case 'pounce': {
      // Кошачий прыжок к экрану: присела → бросок вперёд-вверх, лапки вперёд, «мяу».
      const crouch = Math.max(bump(seg(p, 0, 0.4)), bump(seg(p, 0.68, 1)));
      const air = bump(seg(p, 0.3, 0.75));
      return {
        bones: {
          spine: [0.3 * crouch + 0.25 * air, 0, 0],
          chest: [0.1 * air, 0, 0],
          head: [-0.2 * crouch - 0.35 * air, 0, 0],
          leftUpperLeg: [-0.7 * crouch - 0.2 * air, 0, 0],
          rightUpperLeg: [-0.7 * crouch - 0.2 * air, 0, 0],
          leftLowerLeg: [1.2 * crouch + 0.5 * air, 0, 0],
          rightLowerLeg: [1.2 * crouch + 0.5 * air, 0, 0],
          leftFoot: [-0.5 * crouch + 0.3 * air, 0, 0],
          rightFoot: [-0.5 * crouch + 0.3 * air, 0, 0],
          leftUpperArm: [0.3 * crouch, -1.3 * air, -ARM_DOWN + 0.2 * crouch + 0.9 * air],
          rightUpperArm: [0.3 * crouch, 1.3 * air, ARM_DOWN - 0.2 * crouch - 0.9 * air],
          leftLowerArm: [0, -0.4 * air, 0],
          rightLowerArm: [0, 0.4 * air, 0],
          leftHand: [0, 0, -0.8 * air],
          rightHand: [0, 0, 0.8 * air],
        },
        lift: -0.12 * crouch + 0.22 * air,
        face: { happy: 0.5 + 0.3 * air, aa: 0.6 * air },
      };
    }
    case 'beckon': {
      // Манит пальчиком «иди сюда»: рука вперёд ладонью вверх, кисть зовёт, взгляд с прищуром.
      const call = Math.max(0, wobble(p, 3.5)) * smooth(seg(p, 0.1, 0.25)) * (1 - smooth(seg(p, 0.85, 1)));
      const on = inOut(p, 0.2, 0.85);
      return {
        bones: {
          rightUpperArm: [0, 0.6 * on, ARM_DOWN - 0.3 * on],
          rightLowerArm: [0, 0.2 + 1.2 * on + 0.6 * call, -0.6 * on],
          rightHand: [0, 0, 0.2 + 0.5 * call],
          head: [0.1 * on, -0.08 * on, 0.16 * on],
          spine: [0.06 * on, -0.06 * on, 0.04 * on],
          hips: [0, 0.08 * on, -0.05 * on],
          leftUpperLeg: [-0.08 * on, 0, 0],
          leftLowerLeg: [0.2 * on, 0, 0],
        },
        face: { happy: 0.5 * on, blink: 0.35 * on },
      };
    }
    case 'sway': {
      // Покачивает бёдрами, руки на бёдрах, колени по очереди.
      const s = wobble(p, 3);
      const on = inOut(p, 0.12, 0.9);
      return {
        bones: {
          hips: [0, 0.16 * s * on, 0.13 * s * on],
          spine: [0, -0.1 * s * on, -0.12 * s * on],
          chest: [-0.03, -0.04 * s * on, -0.05 * s * on],
          head: [0.03, 0.06 * s * on, 0.12 * s * on],
          leftUpperArm: [0, 0.35, -0.95],
          rightUpperArm: [0, -0.35, 0.95],
          leftLowerArm: [0, 1.4, 0],
          rightLowerArm: [0, -1.4, 0],
          leftHand: [0, 0, 0.4],
          rightHand: [0, 0, -0.4],
          leftUpperLeg: [0, 0, -0.1 * s * on],
          rightUpperLeg: [0, 0, -0.1 * s * on],
          leftLowerLeg: [0.25 * Math.max(0, -s) * on, 0, 0],
          rightLowerLeg: [0.25 * Math.max(0, s) * on, 0, 0],
        },
        face: { happy: 0.55 },
      };
    }
    case 'glance': {
      // Отворачивается и смотрит через плечо, подмигивает.
      const turn = inOut(p, 0.3, 0.82);
      const wink = bump(seg(p, 0.45, 0.7));
      return {
        bones: {
          hips: [0, 0.95 * turn, 0],
          spine: [-0.04 * turn, -0.15 * turn, 0.04 * turn],
          chest: [-0.04 * turn, -0.12 * turn, 0],
          neck: [0, -0.25 * turn, 0],
          head: [0.04 * turn, -0.42 * turn, -0.14 * turn],
          leftUpperArm: [0, 0.35 * turn, -ARM_DOWN + 0.25 * turn],
          leftLowerArm: [0, 1.4 * turn, 0],
          leftHand: [0, 0, 0.4 * turn],
          rightLowerLeg: [0.25 * turn, 0, 0],
          rightFoot: [-0.15 * turn, 0, 0],
        },
        face: { happy: 0.4 * turn, blinkLeft: wink },
      };
    }
    case 'lean': {
      // Наклоняется к экрану, руки на коленях, смотрит снизу вверх, покачивается.
      const on = inOut(p, 0.22, 0.82);
      const sw = wobble(p, 1.5) * on;
      return {
        bones: {
          hips: [0.35 * on, 0.05 * sw, 0],
          spine: [0.25 * on, 0, 0.05 * sw],
          chest: [0.12 * on, 0, 0],
          neck: [-0.2 * on, 0, 0],
          head: [-0.35 * on, 0.06 * sw, 0.12 * sw],
          leftUpperLeg: [-0.5 * on, 0, 0],
          rightUpperLeg: [-0.5 * on, 0, 0],
          leftLowerLeg: [0.3 * on, 0, 0],
          rightLowerLeg: [0.3 * on, 0, 0],
          leftFoot: [-0.15 * on, 0, 0],
          rightFoot: [-0.15 * on, 0, 0],
          leftUpperArm: [0.05, -0.55 * on, -ARM_DOWN + 0.05 * on],
          rightUpperArm: [0.05, 0.55 * on, ARM_DOWN - 0.05 * on],
          leftLowerArm: [0, -0.18 - 0.2 * on, 0],
          rightLowerArm: [0, 0.18 + 0.2 * on, 0],
        },
        lift: -0.04 * on,
        face: { happy: 0.5 * on, blink: 0.2 * on },
      };
    }
    case 'arch': {
      // Сладко потягивается: руки высоко над головой, прогиб в спине, бедро вбок, глаза закрыты.
      const s = bump(seg(p, 0.05, 0.95));
      const side = Math.sin(p * Math.PI * 2) * s;
      return {
        bones: {
          leftUpperArm: [0, 0, -ARM_DOWN + 2.75 * s],
          rightUpperArm: [0, 0, ARM_DOWN - 2.75 * s],
          leftLowerArm: [0, -0.3 * s, 0.35 * s],
          rightLowerArm: [0, 0.3 * s, -0.35 * s],
          hips: [-0.06 * s, 0, 0.1 * side],
          spine: [-0.18 * s, 0, -0.08 * side],
          chest: [-0.16 * s, 0, -0.05 * side],
          head: [-0.22 * s, 0, 0.1 * side],
          rightUpperLeg: [-0.06 * s, 0, 0],
          rightLowerLeg: [0.2 * s, 0, 0],
          rightFoot: [0.35 * s, 0, 0],
        },
        lift: 0.025 * s,
        face: { blink: 0.9 * s, aa: 0.35 * bump(seg(p, 0.3, 0.7)), relaxed: 0.4 * s },
      };
    }
    case 'party': {
      // Энергичный танец: бёдра и плечи на каждую долю, руки над головой «волной», подскоки.
      const beat = wobble(p, 12);
      const side = wobble(p, 6);
      const up = Math.max(0, wobble(p, 3));
      return {
        bones: {
          hips: [0, 0.3 * side, 0.1 * beat],
          spine: [-0.04, -0.15 * side, -0.1 * beat],
          chest: [-0.04, -0.1 * side, -0.06 * beat],
          head: [-0.08, 0.12 * side, 0.15 * beat],
          leftUpperArm: [0.1, 0, -1.0 + 2.4 * up + 0.15 * beat],
          rightUpperArm: [0.1, 0, 1.0 - 2.4 * up + 0.15 * beat],
          leftLowerArm: [0, -0.9 + 0.8 * up, 0.25 * side],
          rightLowerArm: [0, 0.9 - 0.8 * up, 0.25 * side],
          leftHand: [0, 0, 0.4 * beat],
          rightHand: [0, 0, 0.4 * beat],
          leftUpperLeg: [-0.15 * Math.max(0, side), 0, 0],
          rightUpperLeg: [-0.15 * Math.max(0, -side), 0, 0],
          leftLowerLeg: [0.4 * Math.max(0, side), 0, 0],
          rightLowerLeg: [0.4 * Math.max(0, -side), 0, 0],
        },
        lift: 0.05 * Math.abs(beat),
        face: { happy: 0.8 },
      };
    }
    // ——— Соблазнительные позы (симпатия 80–100). Одетая, дразнит хозяина языком тела. ———
    default:
      return null;
  }
}
