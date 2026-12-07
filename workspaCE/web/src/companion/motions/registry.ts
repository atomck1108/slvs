import type { BuiltinMotion, Pose } from './types.ts';
import { armsDown } from './math.ts';
import { basicPose } from './basic.ts';
import { playfulPose } from './playful.ts';
import { flirtPose } from './flirt.ts';
import { teasingPose } from './teasing.ts';

/** Поза движения на доле `p` (0…1); `t` — время сцены, с (для удерживаемых поз). */
export function motionPose(name: BuiltinMotion, p: number, t = 0): Pose {
  return (
    basicPose(name, p, t) ??
    playfulPose(name, p) ??
    flirtPose(name, p, t) ??
    teasingPose(name, p, t) ?? { bones: armsDown() }
  );
}
