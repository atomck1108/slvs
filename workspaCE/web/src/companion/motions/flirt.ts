import type { Pose, BuiltinMotion } from './types.ts';
import { ARM_DOWN, TAU, smooth, seg, bump, wobble, wrap, handsOnHips, handOnHip, handsBehindHead, inOut } from './math.ts';

/** Соблазнительные позы (симпатия 80–100), первая часть: от прикуса пальца до лежания. Возвращает `null`, если движение не из этой группы. */
export function flirtPose(name: BuiltinMotion, p: number, t: number): Pose | null {
  switch (name) {
    case 'fingerbite': {
      // Прикусывает кончик пальца, смотрит исподлобья с поволокой, бедро вбок.
      const on = inOut(p, 0.2, 0.85);
      const bite = on * (0.7 + 0.3 * Math.max(0, wobble(p, 2)));
      return {
        bones: {
          rightUpperArm: [0, 0.75 * on, ARM_DOWN - 0.55 * on],
          rightLowerArm: [0, 0.2 + 2.05 * on, -0.6 * on],
          rightHand: [0, 0, 0.35 * on],
          leftUpperArm: [0.3 * on, -0.25 * on, -ARM_DOWN + 0.05 * on],
          leftLowerArm: [0, -0.18 - 1.3 * on, 0],
          head: [0.16 * on, -0.1 * on, -0.14 * on],
          neck: [0.05 * on, 0, 0],
          spine: [0.04 * on, 0.06 * on, 0.04 * on],
          hips: [0, 0.14 * on, -0.07 * on],
          leftUpperLeg: [-0.12 * on, 0, 0.08 * on],
          leftLowerLeg: [0.3 * on, 0, 0],
          leftFoot: [-0.12 * on, 0, 0],
        },
        face: { relaxed: 0.55 * on, blink: 0.38 * on, ih: 0.35 * bite },
      };
    }
    case 'pout': {
      // Ладони обнимают лицо, локти сведены, подалась к экрану и тянет губки бантиком.
      const on = inOut(p, 0.2, 0.85);
      const sw = wobble(p, 1.5) * on;
      return {
        bones: {
          leftUpperArm: [0, -0.85 * on, -ARM_DOWN + 0.45 * on],
          rightUpperArm: [0, 0.85 * on, ARM_DOWN - 0.45 * on],
          leftLowerArm: [0, -0.18 - 2.3 * on, 0.45 * on],
          rightLowerArm: [0, 0.18 + 2.3 * on, -0.45 * on],
          leftHand: [0, 0, -0.35 * on],
          rightHand: [0, 0, 0.35 * on],
          hips: [0.06 * on, 0.05 * sw, 0],
          spine: [0.12 * on, 0, 0.03 * sw],
          chest: [0.04 * on, 0, 0],
          head: [-0.04 * on, 0.05 * sw, 0.12 * sw],
          leftLowerLeg: [0.15 * on, 0, 0],
          leftUpperLeg: [-0.06 * on, 0, 0],
        },
        face: { ou: 0.85 * on, blink: 0.45 * on, happy: 0.2 * on, blinkRight: 0.5 * bump(seg(p, 0.6, 0.8)) },
      };
    }
    case 'swirl': {
      // Медленно ведёт бёдрами по кругу, руки на бёдрах, взгляд с поволокой.
      const on = inOut(p, 0.12, 0.9);
      const a = p * TAU * 3;
      const x = Math.cos(a) * on;
      const z = Math.sin(a) * on;
      return {
        bones: {
          ...handsOnHips(on),
          hips: [0.1 * x, 0.08 * z, 0.13 * z],
          spine: [-0.08 * x, -0.05 * z, -0.12 * z],
          chest: [-0.05 * x, -0.03 * z, -0.05 * z],
          head: [0.04, 0.05 * z, 0.1 * z],
          leftUpperLeg: [0, 0, -0.09 * z],
          rightUpperLeg: [0, 0, -0.09 * z],
          leftLowerLeg: [0.2 * Math.max(0, -z), 0, 0],
          rightLowerLeg: [0.2 * Math.max(0, z), 0, 0],
        },
        face: { relaxed: 0.5 * on, blink: 0.3 * on, happy: 0.25 * on },
      };
    }
    case 'twirl': {
      // Медленно кружится с руками в стороны и, остановившись, ловит воздушный поцелуй.
      const turn = smooth(seg(p, 0.05, 0.6));
      const kiss = inOut(seg(p, 0.55, 1), 0.3, 0.75);
      const blow = bump(seg(p, 0.72, 0.98));
      const open = bump(seg(p, 0.02, 0.62));
      return {
        bones: {
          hips: [0, wrap(TAU * turn), 0],
          leftUpperArm: [0, -0.2 * open, -ARM_DOWN + 0.6 * open],
          rightUpperArm: [0, 0.75 * kiss + 0.5 * blow, ARM_DOWN - 0.6 * open - 0.55 * kiss - 0.4 * blow],
          leftLowerArm: [0, -0.18 - 0.4 * open, 0.4 * open],
          rightLowerArm: [0, 0.18 + 2.0 * kiss - 1.6 * blow, -0.6 * kiss + 0.4 * blow],
          rightHand: [0, 0, 0.2 * kiss],
          head: [0.04 * kiss, -0.05 * kiss, 0.1 * Math.sin(turn * Math.PI) - 0.12 * kiss],
          leftUpperLeg: [-0.1 * open, 0, 0],
          leftLowerLeg: [0.35 * open, 0, 0],
        },
        lift: 0.015 * Math.sin(turn * Math.PI),
        face: { happy: 0.55 * open + 0.4 * blow, ou: 0.8 * kiss * (1 - blow), blink: 0.5 * kiss * (1 - blow), blinkLeft: blow },
      };
    }
    case 'flaunt': {
      // Руки за головой, изгиб «песочные часы»: бедро вбок, грудь вперёд, медленно перетекает.
      const on = inOut(p, 0.22, 0.85);
      const s = Math.sin(p * TAU) * on;
      return {
        bones: {
          ...handsBehindHead('both', on),
          hips: [-0.04 * on, 0.12 * s, -0.14 * on + 0.06 * s],
          spine: [-0.1 * on, -0.08 * s, 0.1 * on - 0.05 * s],
          chest: [-0.12 * on, -0.04 * s, 0.05 * on],
          head: [-0.08 * on, 0.06 * s, 0.14 * on],
          leftUpperLeg: [-0.12 * on, 0, 0.1 * on],
          leftLowerLeg: [0.32 * on, 0, 0],
          leftFoot: [-0.2 * on, 0, 0],
          rightUpperLeg: [0, 0, 0.06 * on],
        },
        face: { relaxed: 0.55 * on, blink: 0.45 * on, aa: 0.12 * on },
      };
    }
    case 'caress': {
      // Левая рука за головой, правая медленно скользит по боку и бедру вниз, бедро навстречу руке.
      const on = inOut(p, 0.18, 0.88);
      const slide = smooth(seg(p, 0.2, 0.8));
      return {
        bones: {
          ...handsBehindHead('left', on),
          // От талии по боку к бедру: локоть опускается, предплечье распрямляется.
          rightUpperArm: [0.15 * on * (1 - slide), 0, ARM_DOWN + (-0.4 + 0.55 * slide) * on],
          rightLowerArm: [0, (0.18 + 0.1 - 0.05 * slide) * on, (1.75 - 1.65 * slide) * on],
          rightHand: [0, 0, -0.25 * on],
          hips: [0, -0.1 * on, (0.06 + 0.08 * slide) * on],
          spine: [-0.05 * on, 0.06 * on, -0.08 * on],
          chest: [-0.06 * on, 0, -0.04 * on],
          head: [(0.12 * slide - 0.06) * on, (0.15 - 0.2 * slide) * on, -0.12 * on],
          rightUpperLeg: [-0.1 * on, 0, -0.06 * on],
          rightLowerLeg: [0.28 * on, 0, 0],
          rightFoot: [-0.15 * on, 0, 0],
        },
        face: { relaxed: 0.6 * on, blink: 0.42 * on, aa: 0.15 * on },
      };
    }
    case 'lure': {
      // «Иди сюда»: подалась вперёд, манит пальчиком, второй рукой — на бедро, прикусывает губу.
      const on = inOut(p, 0.18, 0.85);
      const call = Math.max(0, wobble(p, 3)) * smooth(seg(p, 0.15, 0.3)) * (1 - smooth(seg(p, 0.8, 0.95)));
      return {
        bones: {
          rightUpperArm: [0, 0.75 * on, ARM_DOWN - 0.45 * on],
          rightLowerArm: [0, 0.2 + 1.0 * on + 0.65 * call, -0.5 * on],
          rightHand: [0, 0, 0.15 + 0.55 * call],
          ...handOnHip('left', on),
          hips: [0.08 * on, 0.1 * on, -0.08 * on],
          spine: [0.14 * on, -0.06 * on, 0.06 * on],
          chest: [0.06 * on, 0, 0],
          head: [0.04 * on, -0.06 * on, 0.16 * on],
          leftUpperLeg: [-0.1 * on, 0, 0.05 * on],
          leftLowerLeg: [0.28 * on, 0, 0],
        },
        face: { relaxed: 0.5 * on, blink: 0.4 * on, ih: 0.3 * on, blinkRight: 0.8 * bump(seg(p, 0.65, 0.82)) },
      };
    }
    case 'lounge': {
      // Сидит нога на ногу вполоборота, откинулась, верхняя нога лениво покачивается.
      const swing = Math.sin(t * 1.3);
      return {
        bones: {
          hips: [-0.05, 0.45, 0],
          spine: [-0.08, -0.15 + 0.03 * Math.sin(t * 0.5), 0.04],
          chest: [-0.05, -0.1, 0],
          neck: [0, -0.08, 0],
          head: [0.04, -0.12 + 0.05 * Math.sin(t * 0.4), 0.12],
          leftUpperLeg: [-1.45, 0, 0.04],
          leftLowerLeg: [1.4, 0, 0],
          leftFoot: [0.15, 0, 0],
          rightUpperLeg: [-1.7, 0, 0.32],
          rightLowerLeg: [1.3 + 0.2 * swing, 0, 0],
          rightFoot: [-0.25, 0, 0],
          leftUpperArm: [0, -0.6, -1.0],
          rightUpperArm: [0, 0.6, 1.0],
          leftLowerArm: [0, -0.75, 0],
          rightLowerArm: [0, 0.75, 0],
        },
        sink: 0.47,
        face: { relaxed: 0.45, blink: 0.3, happy: 0.25 },
      };
    }
    case 'kneel': {
      // На коленях, села на пятки, ладони между коленей, плечи сведены, покачивает головой.
      const sw = Math.sin(t * 0.7);
      return {
        bones: {
          hips: [0.05, 0.04 * sw, 0],
          spine: [0.14, 0, 0.03 * sw],
          chest: [0.06, 0, 0],
          neck: [-0.04, 0, 0],
          head: [-0.08 + 0.03 * Math.sin(t * 0.5), 0.06 * sw, 0.16 * Math.sin(t * 0.35)],
          leftShoulder: [0, 0, 0.08],
          rightShoulder: [0, 0, -0.08],
          leftUpperLeg: [-1.3, 0, 0.15],
          rightUpperLeg: [-1.3, 0, -0.15],
          leftLowerLeg: [2.75, 0, 0],
          rightLowerLeg: [2.75, 0, 0],
          leftFoot: [0.9, 0, 0],
          rightFoot: [0.9, 0, 0],
          leftUpperArm: [-0.6, 0, -1.48],
          rightUpperArm: [-0.6, 0, 1.48],
          leftLowerArm: [0, -0.3, 0],
          rightLowerArm: [0, 0.3, 0],
          leftHand: [0, 0, -0.3],
          rightHand: [0, 0, 0.3],
        },
        sink: 0.74,
        face: { happy: 0.45, blink: 0.22, ou: 0.15 },
      };
    }
    case 'recline': {
      // Лежит на боку лицом к хозяину, голова на ладони, верхняя нога согнута и покачивается.
      const sw = Math.sin(t * 0.8);
      return {
        bones: {
          hips: [0, 0, 1.45],
          spine: [0, 0, -0.32],
          chest: [0, 0, -0.28],
          neck: [0, 0, -0.18],
          head: [0.05, -0.45, -0.35 + 0.04 * Math.sin(t * 0.5)],
          rightUpperArm: [0, 0.35, 0.75],
          rightLowerArm: [0, 0.4, -2.7],
          rightHand: [0, 0, -0.4],
          leftUpperArm: [0, 0.15, -1.3],
          leftLowerArm: [0, -0.25, 0],
          leftUpperLeg: [-0.75 + 0.08 * sw, 0, 0.05],
          leftLowerLeg: [1.05 + 0.15 * sw, 0, 0],
          leftFoot: [0.3, 0, 0],
          rightUpperLeg: [-0.2, 0, 0],
          rightLowerLeg: [0.45, 0, 0],
          rightFoot: [0.3, 0, 0],
        },
        sink: 0.82,
        yaw: 0.9,
        face: { relaxed: 0.5, blink: 0.3, happy: 0.3 },
      };
    }
    default:
      return null;
  }
}
