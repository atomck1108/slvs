// Куда повёрнут аватар всем телом (чистая логика, без three.js; сцена `stage.ts` только применяет).
// В покое время от времени выбирает новый поворот: чуть в сторону, вполоборота, в профиль, изредка
// ненадолго спиной. Речь, ответ куратора или мини-чата — поворачивается лицом и какое-то время стоит
// так. Касание, поглаживание и движения (позы) тело не разворачивают: поза играет при том угле, где
// аватар стоит (хозяин может гладить спинку), поворот держится, новый не начинается. Курсор над
// моделью — только оглядывается. По команде (тег `[turn:…]`) поворачивается на заданный угол и держит
// его `COMMAND_HOLD` с: ни прогулка, ни речь, ни «занята» не разворачивают; новый ответ — снова к хозяину.
// Повёрнутая иногда оглядывается на хозяина и сама: поворот раскладывается по позвоночнику, груди,
// шее и голове и не больше `NECK_MAX`.

const DEG = Math.PI / 180;

/** Режим поворотов: все, спокойный (реже, меньше, без спины), выключены. */
export type FacingMode = 'full' | 'calm' | 'off';

/**
 * Плавный режим (60 кадров/с) — все повороты; экономный (окно без GPU, 30 и меньше кадров/с) —
 * спокойный; системное «уменьшить движение» — без поворотов.
 */
export function facingMode(smooth: boolean, reducedMotion: boolean): FacingMode {
  if (reducedMotion) return 'off';
  return smooth ? 'full' : 'calm';
}

/** Насколько голова с шеей и грудью может обернуться относительно таза (≈70°). */
export const NECK_MAX = 70 * DEG;
/** Спиной: угол и сколько стоит так (с), потом обратно. */
export const BACK = Math.PI;
const BACK_HOLD: [number, number] = [2, 4];
/** Пауза до следующего поворота в покое (с). */
const WANDER: Record<Exclude<FacingMode, 'off'>, [number, number]> = { full: [12, 35], calm: [30, 70] };
/** После взаимодействия стоит лицом ещё столько (с). */
const QUIET: [number, number] = [8, 15];
/** Пружина поворота: собственная частота (рад/с) в покое и к хозяину; предел скорости (рад/с). */
const SPRING = { wander: 1.6, attend: 3.6 };
export const MAX_SPEED = 1.8;

const lerp = (a: number, b: number, r: number) => a + (b - a) * r;
const clamp = (x: number, a: number, b: number) => Math.max(a, Math.min(b, x));

export interface Turn {
  /** Угол тела, рад (+ — против часовой сверху). */
  yaw: number;
  /** Сколько держать до следующего выбора (с). */
  hold: number;
  back: boolean;
}

/**
 * Следующий поворот по случайным `r1..r3` (0…1). Полный режим: лицом 20 %, чуть в сторону ±20–40°
 * 35 %, вполоборота/профиль ±60–90° 35 %, спиной 10 %. Спокойный: лицом 40 %, ±15–35° 60 %. После
 * спины — не спиной снова.
 */
export function pickTurn(r1: number, r2: number, r3: number, mode: FacingMode, wasBack = false): Turn {
  const side = r2 < 0.5 ? -1 : 1;
  const wander = (m: Exclude<FacingMode, 'off'>) => lerp(WANDER[m][0], WANDER[m][1], r3);
  if (mode === 'off') return { yaw: 0, hold: 60, back: false };
  if (mode === 'calm') {
    if (r1 < 0.4) return { yaw: 0, hold: wander('calm'), back: false };
    return { yaw: side * lerp(15, 35, (r2 * 2) % 1) * DEG, hold: wander('calm'), back: false };
  }
  if (r1 < 0.2) return { yaw: 0, hold: wander('full'), back: false };
  if (r1 < 0.55) return { yaw: side * lerp(20, 40, (r2 * 2) % 1) * DEG, hold: wander('full'), back: false };
  if (r1 < 0.9 || wasBack) return { yaw: side * lerp(60, 90, (r2 * 2) % 1) * DEG, hold: wander('full'), back: false };
  return { yaw: side * BACK, hold: lerp(BACK_HOLD[0], BACK_HOLD[1], r3), back: true };
}

/**
 * Сигналы кадра. Лицом к хозяину: `speaking`, разовые `reply` (новый ответ — отменяет команду), `nudge`
 * и `busyStart`. `touch` — касание или
 * поглаживание, `motion` — играет движение (поза): поворот держится. `hover` — курсор над моделью:
 * только оглядывается.
 */
export interface FacingSignals {
  /** Разовый «к хозяину» от реплики или реакции: команду `[turn:…]` не отменяет. */
  nudge?: boolean;
  hover?: boolean;
  touch?: boolean;
  speaking?: boolean;
  motion?: boolean;
  reply?: boolean;
  busyStart?: boolean;
}

/** Повернуться лицом к хозяину. */
export function attending(s: FacingSignals): boolean {
  return !!(s.speaking || s.reply || s.nudge || s.busyStart);
}

/** После касания новый поворот — не раньше чем через столько (с). */
export const TOUCH_CALM = 5;

export interface FacingState {
  /** Текущий угол тела и скорость (рад, рад/с). */
  yaw: number;
  vel: number;
  /** Цель. */
  target: number;
  /** Когда выбирать следующий поворот (время сцены, с). */
  nextAt: number;
  /** Сейчас спиной (следующий выбор — не спиной). */
  back: boolean;
  /** Поворот к хозяину или по команде — быстрее, пока не дойдёт. */
  fast: boolean;
  /** До какого времени держит угол по команде (`[turn:…]`). */
  cmdUntil: number;
  /** Оглядывание на хозяина: вес 0…1, когда кончается и когда следующее. */
  glance: number;
  glanceUntil: number;
  glanceAt: number;
}

export function initialFacing(t = 0): FacingState {
  return { yaw: 0, vel: 0, target: 0, nextAt: t + 10, back: false, fast: false, cmdUntil: 0, glance: 0, glanceUntil: 0, glanceAt: t + 4 };
}

/** Через сколько (с) снова оглянуться и сколько смотреть. */
export function nextGlance(r1: number, r2: number): { wait: number; hold: number } {
  return { wait: lerp(4, 12, r1), hold: lerp(1.2, 2.8, r2) };
}

/**
 * Шаг поворота за `dt`. `rand` — источник случайных чисел (в тестах свой). Взаимодействие — цель 0,
 * пауза `QUIET` после него; в покое — по `nextAt` новый поворот. Угол идёт к цели пружиной без
 * перерегулирования (плавно разгоняется и тормозит), скорость не больше `MAX_SPEED`.
 */
export function facingStep(s: FacingState, t: number, dt: number, sig: FacingSignals, mode: FacingMode, rand: () => number = Math.random): FacingState {
  let { target, nextAt, back, fast, cmdUntil, glance, glanceUntil, glanceAt } = s;
  // Новый ответ отменяет команду; речь и «занята» во время команды угол не трогают.
  if (sig.reply) cmdUntil = 0;
  const commanded = t < cmdUntil;
  const att = attending(sig) && !commanded;
  if (commanded) {
    // Держит угол команды: нечего решать.
  } else if (att) {
    target = 0;
    back = false;
    fast = true;
    // Прежний поворот отменён: снова — через паузу от последнего сигнала.
    nextAt = t + lerp(QUIET[0], QUIET[1], rand());
  } else if (mode === 'off') {
    target = 0;
    back = false;
  } else if (sig.touch || sig.motion) {
    // Гладят или играет поза — стоит как стояла (и спиной — не уходит посреди массажа).
    nextAt = Math.max(nextAt, t + TOUCH_CALM);
  } else if (t >= nextAt) {
    const turn = pickTurn(rand(), rand(), rand(), mode, back);
    target = turn.yaw;
    fast = false;
    back = turn.back;
    nextAt = t + turn.hold;
  }

  // Пружина с критическим затуханием: x'' = w²(цель − x) − 2w·x'.
  const w = fast ? SPRING.attend : SPRING.wander;
  let { yaw, vel } = s;
  const steps = Math.max(1, Math.ceil(dt / (1 / 60)));
  const h = dt / steps;
  for (let i = 0; i < steps; i++) {
    vel += (w * w * (target - yaw) - 2 * w * vel) * h;
    vel = clamp(vel, -MAX_SPEED, MAX_SPEED);
    yaw += vel * h;
  }
  if (Math.abs(target - yaw) < 1e-4 && Math.abs(vel) < 1e-3) {
    yaw = target;
    vel = 0;
    fast = false;
  }

  // Оглядывание: только повёрнутой, когда тело уже почти стоит; курсор над моделью — сразу.
  const turned = Math.abs(yaw) > 15 * DEG && Math.abs(vel) < 0.3;
  let want = 0;
  if (!att && turned && sig.hover) want = 1;
  else if (!att && turned && (mode !== 'off' || commanded)) {
    if (t >= glanceAt && t >= glanceUntil) {
      const g = nextGlance(rand(), rand());
      glanceUntil = t + g.hold;
      glanceAt = glanceUntil + g.wait;
    }
    want = t < glanceUntil ? 1 : 0;
  } else if (t >= glanceUntil) glanceAt = Math.max(glanceAt, t + 2);
  glance += (want - glance) * (1 - Math.exp(-dt * 3));
  if (glance < 1e-3) glance = 0;

  return { yaw, vel, target, nextAt, back, fast, cmdUntil, glance, glanceUntil, glanceAt };
}

/** Сколько держать угол по команде (с), потом — снова сама. */
export const COMMAND_HOLD = 40;

/**
 * Угол тега `[turn:…]`, рад: `front` 0, `left` +90°, `right` −90°, `back` 180°, число — градусы
 * (−180…180). Знак: «+» — к своей левой руке (против часовой сверху; у VRM левая сторона — +X, корень
 * с углом +90° смотрит на +X). Неизвестное — `null`.
 */
export function turnAngle(name: string): number | null {
  const n = name.trim().toLowerCase();
  const named: Record<string, number> = { front: 0, left: 90, right: -90, back: 180 };
  const deg = n in named ? named[n] : /^[+-]?\d{1,3}$/.test(n) ? Number(n) : NaN;
  if (!Number.isFinite(deg)) return null;
  return clamp(deg, -180, 180) * DEG;
}

/** Повернуться по команде: угол `yaw` (рад) и держать `hold` с; прогулка — после. */
export function commandTurn(s: FacingState, t: number, yaw: number, hold = COMMAND_HOLD): FacingState {
  const target = clamp(yaw, -BACK, BACK);
  return { ...s, target, back: Math.abs(target) > 150 * DEG, fast: true, cmdUntil: t + hold, nextAt: t + hold, glanceAt: Math.max(s.glanceAt, t + 3) };
}

/** Повороты костей корпуса и головы (y, рад) — та же доля на каждой. */
export interface Twist {
  spine: number;
  chest: number;
  neck: number;
  head: number;
}
const TWIST_SHARE: Twist = { spine: 0.15, chest: 0.25, neck: 0.25, head: 0.35 };

/**
 * Обернуться к хозяину при угле тела `yaw` с весом `w`: суммарно −yaw, но не больше `NECK_MAX`
 * (спиной — через плечо, остальное доворачивают глаза, сколько могут).
 */
export function glanceTwist(yaw: number, w: number): Twist {
  const total = clamp(-yaw, -NECK_MAX, NECK_MAX) * clamp(w, 0, 1);
  return {
    spine: total * TWIST_SHARE.spine,
    chest: total * TWIST_SHARE.chest,
    neck: total * TWIST_SHARE.neck,
    head: total * TWIST_SHARE.head,
  };
}

/**
 * Насколько глаза смотрят вперёд по лицу, а не на хозяина (0 — на хозяина, 1 — вперёд): голова
 * отвёрнута от камеры на `away` рад. До ~25° глаза ещё достают до хозяина, с ~50° — смотрят вперёд.
 */
export function eyesAway(away: number): number {
  const a = Math.abs(away);
  const k = clamp((a - 25 * DEG) / (25 * DEG), 0, 1);
  return k * k * (3 - 2 * k);
}

/**
 * Сколько довернуть бёдра (рад), чтобы при угле тела `yaw` встать спиной к хозяину: кратчайшим
 * путём до 180°. Стоит спиной — почти 0, лицом — полоборота.
 */
export function awayYaw(yaw: number): number {
  const r = (((BACK - yaw) % (2 * Math.PI)) + 2 * Math.PI) % (2 * Math.PI);
  return r > Math.PI ? r - 2 * Math.PI : r;
}

/** Перенос веса во время поворота: наклон таза по скорости (рад/с), без рывков. */
export function turnSway(vel: number): number {
  return 0.05 * clamp(vel / MAX_SPEED, -1, 1);
}
