import type { Pose, BuiltinMotion } from './types.ts';
import { ARM_DOWN, TAU, smooth, seg, bump, wobble, wrap, inOut } from './math.ts';

/** Базовые жесты: приветствие, кивки, танец, поцелуй, сон и т. п. Возвращает `null`, если движение не из этой группы. */
export function basicPose(name: BuiltinMotion, p: number, t: number): Pose | null {
  switch (name) {
    case 'wave':
      return {
        bones: {
          rightUpperArm: [0, 0, -0.45],
          rightLowerArm: [0, 0.25, -1.1 + 0.5 * wobble(p, 3)],
          rightHand: [0, 0, -0.2 + 0.25 * wobble(p, 3)],
          head: [0, -0.08, -0.16 + 0.05 * wobble(p, 1.5)],
          spine: [0, 0.05 * wobble(p, 1.5), 0.08],
          hips: [0, 0.06 * wobble(p, 1.5), -0.04],
        },
        face: { happy: 0.6 },
      };
    case 'nod':
      return { bones: { head: [0.28 * Math.max(0, wobble(p, 2)), 0, 0], neck: [0.08 * Math.max(0, wobble(p, 2)), 0, 0] } };
    case 'shake':
      return { bones: { head: [0.05, 0.35 * wobble(p, 2.5), 0], neck: [0, 0.1 * wobble(p, 2.5), 0] } };
    case 'bow':
      return { bones: { spine: [0.35, 0, 0], chest: [0.2, 0, 0], head: [0.25, 0, 0], leftUpperArm: [0.2, 0, -1.3], rightUpperArm: [0.2, 0, 1.3] } };
    case 'cheer': {
      const hop = Math.max(0, wobble(p, 2));
      return {
        bones: {
          leftUpperArm: [0, 0, 1.25 + 0.15 * wobble(p, 4)],
          rightUpperArm: [0, 0, -1.25 - 0.15 * wobble(p, 4)],
          leftLowerArm: [0, -0.2, 0.3],
          rightLowerArm: [0, 0.2, -0.3],
          head: [-0.1, 0, 0.1 * wobble(p, 2)],
          spine: [-0.06, 0, 0],
        },
        lift: 0.08 * hop,
        face: { happy: 0.8 },
      };
    }
    case 'think':
      return {
        bones: {
          rightUpperArm: [0, 0.7, 0.55],
          rightLowerArm: [0, 2.2, -0.4],
          rightHand: [0, 0, 0.4],
          leftUpperArm: [0.45, 0, -1.05],
          leftLowerArm: [0, -1.3, 0],
          head: [0.08, 0.1, 0.18 + 0.03 * wobble(p, 1)],
        },
      };
    case 'shy':
      return {
        bones: {
          head: [0.3, -0.15 + 0.06 * wobble(p, 1.5), -0.12],
          neck: [0.1, 0, 0],
          spine: [0.06, 0.08 * wobble(p, 1), 0],
          leftUpperArm: [0.5, 0, -1.15],
          rightUpperArm: [0.5, 0, 1.15],
          leftLowerArm: [0, -1.2, 0],
          rightLowerArm: [0, 1.2, 0],
        },
      };
    case 'stretch':
      return {
        bones: {
          leftUpperArm: [0, 0, 1.45],
          rightUpperArm: [0, 0, -1.45],
          leftLowerArm: [0, 0, 0.2],
          rightLowerArm: [0, 0, -0.2],
          spine: [-0.15, 0, 0.12 * wobble(p, 1)],
          chest: [-0.1, 0, 0],
          head: [-0.2, 0, 0],
        },
        lift: 0.02 * Math.sin(p * Math.PI),
      };
    case 'dance': {
      // Такт ~1,25 Гц: бёдра и корпус качаются, руки по очереди вверх, лёгкие подскоки.
      const beat = wobble(p, 8);
      const side = wobble(p, 4);
      const left = Math.max(0, side);
      const right = Math.max(0, -side);
      return {
        bones: {
          hips: [0, 0.28 * side, 0.08 * beat],
          spine: [0, -0.15 * side, -0.09 * beat],
          chest: [0, -0.1 * side, -0.06 * beat],
          head: [-0.05, 0.12 * side, 0.15 * beat],
          leftUpperArm: [0.2, 0, -0.7 + 1.9 * left],
          rightUpperArm: [0.2, 0, 0.7 - 1.9 * right],
          leftLowerArm: [0, -0.9 + 0.7 * left, 0],
          rightLowerArm: [0, 0.9 - 0.7 * right, 0],
          leftHand: [0, 0, 0.3 * beat],
          rightHand: [0, 0, 0.3 * beat],
          leftLowerLeg: [0.32 * left, 0, 0],
          rightLowerLeg: [0.32 * right, 0, 0],
        },
        lift: 0.045 * Math.abs(beat),
        face: { happy: 0.7 },
      };
    }
    case 'heart':
      // Руки дугой над головой — «сердечко».
      return {
        bones: {
          leftUpperArm: [0, 0, 1.25],
          rightUpperArm: [0, 0, -1.25],
          leftLowerArm: [0, -0.1, 1.25],
          rightLowerArm: [0, 0.1, -1.25],
          leftHand: [0, 0, 0.4],
          rightHand: [0, 0, -0.4],
          head: [-0.05, 0, 0.12 * wobble(p, 1)],
          spine: [0, 0, 0.04 * wobble(p, 1)],
        },
      };
    case 'sit': {
      // Садится на невидимый стул вполоборота (спереди так видно, что сидит): бёдра вперёд, колени
      // согнуты, руки на коленях, лицо к зрителю; болтает ножками.
      const swing = Math.sin(t * 1.6);
      return {
        bones: {
          hips: [0, 0.45, 0],
          spine: [0.06, -0.15 + 0.03 * Math.sin(t * 0.5), 0],
          chest: [0.03, -0.1, 0],
          neck: [0, -0.08, 0],
          head: [0.04, -0.1 + 0.06 * Math.sin(t * 0.4), 0.05 * Math.sin(t * 0.3)],
          leftUpperLeg: [-1.45, 0, 0.05],
          rightUpperLeg: [-1.45, 0, -0.05],
          leftLowerLeg: [1.35 + 0.12 * swing, 0, 0],
          rightLowerLeg: [1.35 - 0.12 * swing, 0, 0],
          leftFoot: [0.1, 0, 0],
          rightFoot: [0.1, 0, 0],
          leftUpperArm: [0, -0.55, -1.15],
          rightUpperArm: [0, 0.55, 1.15],
          leftLowerArm: [0, -0.8, 0],
          rightLowerArm: [0, 0.8, 0],
        },
        lift: -0.42,
      };
    }
    case 'sleep': {
      // Дремлет стоя: голова клонится, глаза закрыты, медленное глубокое дыхание.
      const breath = Math.sin(t * 0.9);
      return {
        bones: {
          head: [0.35 + 0.04 * breath, 0.1, 0.25],
          neck: [0.12, 0, 0.05],
          spine: [0.05 + 0.03 * breath, 0, 0.04],
          leftUpperArm: [0.4, 0, -1.1],
          rightUpperArm: [0.4, 0, 1.1],
          leftLowerArm: [0, -1.3, 0],
          rightLowerArm: [0, 1.3, 0],
          leftUpperLeg: [0, 0, 0.04],
          rightLowerLeg: [0.12, 0, 0],
        },
        lift: -0.01,
        face: { blink: 1, relaxed: 0.4 },
      };
    }
    case 'jump': {
      // Присесть → прыжок с руками вверх → приземлиться в присед → выпрямиться.
      const crouch = Math.max(bump(seg(p, 0, 0.38)), bump(seg(p, 0.62, 0.98)));
      const air = bump(seg(p, 0.3, 0.7));
      return {
        bones: {
          spine: [0.25 * crouch - 0.1 * air, 0, 0],
          head: [-0.15 * air, 0, 0],
          leftUpperLeg: [-0.6 * crouch - 0.1 * air, 0, 0],
          rightUpperLeg: [-0.6 * crouch - 0.1 * air, 0, 0],
          leftLowerLeg: [1.1 * crouch + 0.35 * air, 0, 0],
          rightLowerLeg: [1.1 * crouch + 0.35 * air, 0, 0],
          leftFoot: [-0.5 * crouch + 0.3 * air, 0, 0],
          rightFoot: [-0.5 * crouch + 0.3 * air, 0, 0],
          leftUpperArm: [0.3 * crouch, 0, -ARM_DOWN + 2.5 * air],
          rightUpperArm: [0.3 * crouch, 0, ARM_DOWN - 2.5 * air],
        },
        lift: -0.1 * crouch + 0.26 * air,
        face: { happy: 0.6 * air },
      };
    }
    case 'clap': {
      // Ладоши перед грудью: k = 1 — сомкнуты.
      const k = 0.5 + 0.5 * Math.cos(p * TAU * 6);
      return {
        bones: {
          leftUpperArm: [0, -0.6 - 0.25 * k, -1.0],
          rightUpperArm: [0, 0.6 + 0.25 * k, 1.0],
          leftLowerArm: [0, -1.2 - 0.3 * k, 0],
          rightLowerArm: [0, 1.2 + 0.3 * k, 0],
          leftHand: [0, -0.3, 0],
          rightHand: [0, 0.3, 0],
          head: [-0.04 + 0.04 * k, 0, 0.06 * wobble(p, 1.5)],
        },
        lift: 0.012 * k,
      };
    }
    case 'salute':
      // Правая ладонь к виску — «отдать честь», чуть вытянуться.
      return {
        bones: {
          rightUpperArm: [0, 0.5, 0.15],
          rightLowerArm: [0, 2.0, -0.9],
          rightHand: [0, 0, 0.2],
          spine: [-0.05, 0, 0],
          head: [-0.06, -0.05, 0],
          leftUpperArm: [0, 0, -1.3],
        },
      };
    case 'peace': {
      // Знак V у лица, голова набок, подмигивает.
      const wink = bump(seg(p, 0.3, 0.75));
      return {
        bones: {
          rightUpperArm: [0, 0.6, 0.45],
          rightLowerArm: [0, 1.6, -1.1],
          rightHand: [0, 0, 0.2],
          head: [0, -0.1, -0.2],
          spine: [0, 0, 0.06],
        },
        face: { happy: 0.5, blinkRight: wink },
      };
    }
    case 'wink':
      return {
        bones: { head: [0.04, -0.08, -0.16 * bump(seg(p, 0, 1))], neck: [0, 0, -0.04] },
        face: { blinkLeft: bump(seg(p, 0.2, 0.7)), happy: 0.3 },
      };
    case 'kiss': {
      // Пальцы к губам и воздушный поцелуй рукой вперёд.
      const toLips = bump(seg(p, 0, 0.55));
      const blow = bump(seg(p, 0.45, 1));
      return {
        bones: {
          rightUpperArm: [0, 0.75 + 0.5 * blow, 0.65 - 0.4 * blow],
          rightLowerArm: [0, 2.2 * toLips + 0.3 * blow, -0.6 * toLips],
          rightHand: [0, 0, 0.2],
          head: [0.05 - 0.08 * blow, -0.05, -0.12],
          spine: [0, 0, 0.04],
        },
        face: { ou: 0.8 * toLips, blink: 0.6 * toLips, happy: 0.6 * blow },
      };
    }
    case 'shrug': {
      const up = bump(seg(p, 0.1, 0.9));
      return {
        bones: {
          leftShoulder: [0, 0, 0.25 * up],
          rightShoulder: [0, 0, -0.25 * up],
          leftUpperArm: [0, -0.3 * up, -ARM_DOWN + 0.35 * up],
          rightUpperArm: [0, 0.3 * up, ARM_DOWN - 0.35 * up],
          leftLowerArm: [0, -0.4 - 0.9 * up, 0.4 * up],
          rightLowerArm: [0, 0.4 + 0.9 * up, -0.4 * up],
          head: [0, 0, 0.18 * up],
        },
      };
    }
    case 'facepalm': {
      const on = smooth(seg(p, 0, 0.3));
      return {
        bones: {
          rightUpperArm: [0, 0.8 * on, ARM_DOWN - 0.75 * on],
          rightLowerArm: [0, 0.2 + 2.0 * on, -0.3 * on],
          rightHand: [0, 0, 0.3 * on],
          head: [0.3 * on, 0.05 * wobble(p, 2) * on, 0],
          neck: [0.1 * on, 0, 0],
          spine: [0.08 * on, 0, 0],
        },
        face: { sad: 0.4 * on },
      };
    }
    case 'yawn': {
      // Зевок: рука ко рту, голова назад, рот открыт, глаза жмурятся.
      const y = bump(seg(p, 0.05, 0.85));
      return {
        bones: {
          head: [-0.25 * y, 0, 0.05 * y],
          neck: [-0.08 * y, 0, 0],
          spine: [-0.08 * y, 0, 0],
          rightUpperArm: [0, 0.7 * y, ARM_DOWN - 0.7 * y],
          rightLowerArm: [0, 0.2 + 2.1 * y, -0.4 * y],
          leftUpperArm: [0, 0, -ARM_DOWN + 0.15 * y],
          leftShoulder: [0, 0, 0.1 * y],
          rightShoulder: [0, 0, -0.1 * y],
        },
        face: { aa: 0.9 * y, blink: 0.85 * y },
      };
    }
    case 'spin': {
      // Покружиться на месте: полный оборот, руки чуть в стороны.
      const turn = smooth(seg(p, 0.12, 0.88));
      return {
        bones: {
          hips: [0, wrap(TAU * turn), 0],
          leftUpperArm: [0, 0, -0.7],
          rightUpperArm: [0, 0, 0.7],
          head: [-0.05, 0, 0.08 * Math.sin(turn * Math.PI)],
        },
        lift: 0.02 * Math.sin(turn * Math.PI),
        face: { happy: 0.6 },
      };
    }
    case 'point':
      // Указывает вперёд-вбок правой рукой.
      return {
        bones: {
          rightUpperArm: [0, 1.0, 0.1],
          rightLowerArm: [0, 0.15, 0],
          rightHand: [0, 0, 0],
          head: [0, -0.2, 0],
          spine: [0, -0.1, 0],
        },
      };
    case 'hug': {
      // Раскрывает объятия и обнимает воздух.
      const open = bump(seg(p, 0, 0.55));
      const close = smooth(seg(p, 0.45, 0.75)) * (1 - smooth(seg(p, 0.85, 1)));
      return {
        bones: {
          leftUpperArm: [0, -0.4 - 0.9 * close, -0.25 - 0.2 * close],
          rightUpperArm: [0, 0.4 + 0.9 * close, 0.25 + 0.2 * close],
          leftLowerArm: [0, -0.2 - 1.1 * close, 0.1 * open],
          rightLowerArm: [0, 0.2 + 1.1 * close, -0.1 * open],
          head: [-0.05 + 0.12 * close, 0, 0.1 * close],
          spine: [-0.05 * open + 0.06 * close, 0, 0],
        },
        face: { happy: 0.5 + 0.3 * close, blink: 0.5 * close },
      };
    }
    case 'tummy': {
      // Наелась: ладони на животике, правая гладит кругами, корпус чуть назад, глаза довольно щурятся.
      const a = p * TAU * 3;
      return {
        bones: {
          spine: [-0.08, 0, 0.03 * Math.sin(a / 3)],
          chest: [-0.05, 0, 0],
          head: [-0.04, 0.05, 0.12],
          leftUpperArm: [0.1, -0.2, -1.45],
          rightUpperArm: [0.1, 0.2 + 0.06 * Math.sin(a), 1.45 + 0.04 * Math.cos(a)],
          leftLowerArm: [0, -1.3, -0.3],
          rightLowerArm: [0, 1.25 + 0.15 * Math.sin(a), 0.3 + 0.1 * Math.cos(a)],
          leftHand: [0, -0.2, 0],
          rightHand: [0, 0.2, 0],
        },
        face: { happy: 0.7, blink: 0.35 },
      };
    }
    case 'stomp': {
      // Обиженно топает ножкой, руки вниз сжаты.
      const lift = Math.max(0, wobble(p, 3));
      return {
        bones: {
          rightUpperLeg: [-0.5 * lift, 0, 0],
          rightLowerLeg: [0.8 * lift, 0, 0],
          rightFoot: [-0.2 * lift, 0, 0],
          leftUpperArm: [-0.1, 0, -1.35],
          rightUpperArm: [-0.1, 0, 1.35],
          head: [0.1, 0.15 * wobble(p, 1.5), 0],
          spine: [0.05, 0, 0],
        },
        face: { angry: 0.8 },
      };
    }
    case 'yes': {
      // «Есть!»: кулак вверх у плеча → резко к себе, колено вверх, довольная.
      const up = inOut(p, 0.3, 0.85);
      const pull = bump(seg(p, 0.3, 0.75));
      return {
        bones: {
          rightUpperArm: [0, 0.5 * up + 0.1 * pull, ARM_DOWN - 0.6 * up + 0.4 * pull],
          rightLowerArm: [0, 0.2 + 1.8 * up + 0.4 * pull, -0.8 * up + 0.8 * pull],
          rightHand: [0, 0, 0.3 * up],
          spine: [0.12 * pull, 0, 0],
          head: [-0.1 * up + 0.12 * pull, 0, 0.08 * pull],
          leftUpperLeg: [-0.55 * pull, 0, 0],
          leftLowerLeg: [1.0 * pull, 0, 0],
          leftUpperArm: [0.1, 0, -ARM_DOWN + 0.2 * pull],
        },
        lift: 0.03 * pull,
        face: { happy: 0.8 * up },
      };
    }
    case 'paws': {
      // Кошачьи лапки у лица: кулачки у плеч, «умываются» по очереди, голова набок — «ня».
      const a = wobble(p, 3);
      return {
        bones: {
          leftUpperArm: [0, -0.5, -0.6 - 0.1 * a],
          rightUpperArm: [0, 0.5, 0.6 - 0.1 * a],
          leftLowerArm: [0, -2.0, 0.8 + 0.25 * a],
          rightLowerArm: [0, 2.0, -0.8 + 0.25 * a],
          leftHand: [0, 0, -0.8],
          rightHand: [0, 0, 0.8],
          head: [0.04, 0, 0.18 * Math.sin(p * TAU)],
          hips: [0, 0.06 * a, 0],
          spine: [0.04, 0, 0.05 * Math.sin(p * TAU)],
        },
        lift: 0.012 * Math.abs(a),
        face: { happy: 0.75, ou: 0.25 * bump(seg(p, 0.4, 0.7)) },
      };
    }
    default:
      return null;
  }
}
