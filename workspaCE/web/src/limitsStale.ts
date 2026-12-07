/**
 * Лимиты Claude по последним известным цифрам. CLIProxy присылает загрузку окон с ответами модели и забывает её
 * при перезапуске; цифры остаются от последнего ответа и после сброса окна. Панель показывает последние известные
 * (stale у учётки) и не выдаёт за текущие те окна, чей сброс уже прошёл.
 */
export type WindowLike = { utilization: number | null; resetAt: string | null };

export type WindowView = {
  /** Текущая загрузка, %; null — данных нет или окно уже сбросилось. */
  pct: number | null;
  /** Окно сбросилось после последнего замера: загрузка при замере, %. */
  was: number | null;
};

export function windowView(w: WindowLike, now: number = Date.now()): WindowView {
  if (w.utilization === null) return { pct: null, was: null };
  const pct = Math.round(w.utilization * 100);
  const reset = w.resetAt ? Date.parse(w.resetAt) : NaN;
  if (!Number.isNaN(reset) && reset <= now) return { pct: null, was: pct };
  return { pct, was: null };
}

/** Самая большая текущая загрузка среди окон, 0–1 (окна, уже сбросившиеся, не считаются). */
export function worstUtilization(windows: WindowLike[], now: number = Date.now()): number {
  let worst = 0;
  for (const w of windows) {
    const v = windowView(w, now);
    if (v.pct !== null) worst = Math.max(worst, v.pct / 100);
  }
  return worst;
}

/** Есть ли что показать: хотя бы у одного окна известна загрузка. */
export function hasWindowData(windows: WindowLike[]): boolean {
  return windows.some((w) => w.utilization !== null);
}
