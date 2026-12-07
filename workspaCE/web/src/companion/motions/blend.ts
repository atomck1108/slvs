import type { Bone, Euler3, Pose } from './types.ts';
import { smooth } from './math.ts';

/** Огибающая смешивания: плавный вход и выход за `edge` доли длительности. */
export function envelope(p: number, edge = 0.18): number {
  if (p <= 0 || p >= 1) return 0;
  if (p < edge) return smooth(p / edge);
  if (p > 1 - edge) return smooth((1 - p) / edge);
  return 1;
}

/** Огибающая по секундам (для длинных и удерживаемых поз): вход и выход за `fade` с. */
export function envelopeSec(elapsed: number, dur: number, fade = 0.7): number {
  if (elapsed <= 0 || elapsed >= dur) return 0;
  return smooth(elapsed / fade) * smooth((dur - elapsed) / fade);
}

const ZERO: Euler3 = [0, 0, 0];

/** Смесь двух поз: `w` = 0 — `a`, 1 — `b`. Кости, которых нет в `b`, остаются из `a`. */
export function blendPose(a: Pose, b: Pose, w: number): Pose {
  const bones: Pose['bones'] = { ...a.bones };
  for (const k in b.bones) {
    const v = b.bones[k as Bone] as Euler3;
    const from = a.bones[k as Bone] ?? ZERO;
    bones[k as Bone] = [from[0] + (v[0] - from[0]) * w, from[1] + (v[1] - from[1]) * w, from[2] + (v[2] - from[2]) * w];
  }
  const out: Pose = { bones, lift: (a.lift ?? 0) + ((b.lift ?? 0) - (a.lift ?? 0)) * w };
  if (a.sink || b.sink) out.sink = (a.sink ?? 0) + ((b.sink ?? 0) - (a.sink ?? 0)) * w;
  if (a.yaw || b.yaw) out.yaw = (a.yaw ?? 0) + ((b.yaw ?? 0) - (a.yaw ?? 0)) * w;
  if (a.away || b.away) out.away = (a.away ?? 0) + ((b.away ?? 0) - (a.away ?? 0)) * w;
  if (a.face || b.face) {
    const face: Record<string, number> = {};
    for (const k in a.face) face[k] = a.face[k] + ((b.face?.[k] ?? 0) - a.face[k]) * w;
    for (const k in b.face) if (!(k in face)) face[k] = b.face[k] * w;
    out.face = face;
  }
  return out;
}

/** Следующее моргание через 2–6 с (`r` — случайное 0…1); длится 0,15 с. */
export function nextBlink(r: number): number {
  return 2 + r * 4;
}

/** Двойное моргание — примерно каждое седьмое. */
export function doubleBlink(r: number): boolean {
  return r < 0.15;
}

/** Вес моргания на `dt` с от его начала: закрыть и открыть за 0,15 с. */
export function blinkWeight(dt: number): number {
  const D = 0.15;
  if (dt < 0 || dt > D) return 0;
  return Math.sin((dt / D) * Math.PI);
}

/**
 * Микродвижение глаз (саккада): `r1…r3` — случайные 0…1. Чаще мелкий сдвиг рядом с центром,
 * изредка (`away`) — взгляд в сторону подольше. Возвращает смещение взгляда и через сколько с
 * следующее.
 */
export function nextSaccade(r1: number, r2: number, r3: number): { x: number; y: number; hold: number; away: boolean } {
  const away = r3 < 0.12;
  if (away) return { x: (r1 < 0.5 ? -1 : 1) * (0.45 + 0.3 * r2), y: -0.1 + 0.2 * r2, hold: 1.2 + 1.5 * r1, away };
  return { x: (r1 - 0.5) * 0.16, y: (r2 - 0.5) * 0.1, hold: 0.5 + 2 * r3, away };
}
