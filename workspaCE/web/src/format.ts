import type { BranchState, PermissionModeName, Stage, StepState } from '../../shared/types.ts';

export const STAGE_LABEL: Record<Stage, string> = {
  dev: 'В работе',
  review: 'Ревью',
  test: 'Тестирование',
  new: 'Новые',
  deploy: 'Ждут деплоя',
  done: 'Закрытые',
};

export const STAGE_ORDER: Stage[] = ['dev', 'review', 'test', 'new', 'deploy', 'done'];

export const STEP_SYMBOL: Record<StepState, string> = {
  done: 'готово',
  partial: 'частично',
  todo: 'не сделано',
  skip: 'не требуется',
};

export const MODE_LABEL: Record<string, string> = {
  '': 'Из настроек',
  default: 'Спрашивать',
  acceptEdits: 'Правки без вопросов',
  auto: 'Авто',
  plan: 'Только план',
};

export const SELECTABLE_MODES: (PermissionModeName | '')[] = ['', 'default', 'acceptEdits', 'auto', 'plan'];

/** Подписи режима в строке управления чата: короткие, чтобы селект помещался целиком и на телефоне. */
export const MODE_SHORT: Record<string, string> = {
  '': 'По настройкам',
  default: 'Спрашивать',
  acceptEdits: 'Правки сами',
  auto: 'Авто',
  plan: 'Только план',
};


export function modeLabel(mode: string | null | undefined): string {
  if (!mode) return MODE_LABEL[''];
  return MODE_LABEL[mode] ?? mode;
}

const rtf = new Intl.RelativeTimeFormat('ru', { numeric: 'auto' });
const dateFmt = new Intl.DateTimeFormat('ru', { day: 'numeric', month: 'short' });
const dateTimeFmt = new Intl.DateTimeFormat('ru', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });

export function relativeTime(iso: string | null | undefined): string {
  if (!iso) return '';
  const date = new Date(iso);
  const diff = (date.getTime() - Date.now()) / 1000;
  const abs = Math.abs(diff);
  if (abs < 60) return 'только что';
  if (abs < 3600) return rtf.format(Math.round(diff / 60), 'minute');
  if (abs < 86400) return rtf.format(Math.round(diff / 3600), 'hour');
  if (abs < 86400 * 7) return rtf.format(Math.round(diff / 86400), 'day');
  return dateFmt.format(date);
}

export function dateTime(iso: string | null | undefined): string {
  return iso ? dateTimeFmt.format(new Date(iso)) : '';
}

// ---------- время в ленте: абсолютное местное, без «N мин назад» ----------

const hmFmt = new Intl.DateTimeFormat('ru', { hour: '2-digit', minute: '2-digit' });
const dayMonthFmt = new Intl.DateTimeFormat('ru', { day: 'numeric', month: 'short' });
const dayMonthYearFmt = new Intl.DateTimeFormat('ru', { day: 'numeric', month: 'short', year: 'numeric' });
const dayLongFmt = new Intl.DateTimeFormat('ru', { day: 'numeric', month: 'long' });
const dayLongYearFmt = new Intl.DateTimeFormat('ru', { day: 'numeric', month: 'long', year: 'numeric' });
const fullFmt = new Intl.DateTimeFormat('ru', {
  day: 'numeric',
  month: 'long',
  year: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
});

function parseTime(iso: string | null | undefined): Date | null {
  if (!iso) return null;
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? null : d;
}

/** Местный день: «2026-11-13». */
export function dayKey(iso: string | null | undefined): string {
  const d = parseTime(iso);
  if (!d) return '';
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

/** Сколько местных суток между днём `d` и днём `now` (0 — сегодня, 1 — вчера). */
function daysAgo(d: Date, now: Date): number {
  const a = Date.UTC(d.getFullYear(), d.getMonth(), d.getDate());
  const b = Date.UTC(now.getFullYear(), now.getMonth(), now.getDate());
  return Math.round((b - a) / 86_400_000);
}

/**
 * Время события одной строкой, в местном поясе: «14:05», «вчера 14:05», «12 нояб. 09:30»,
 * другой год — «12 нояб. 2025 г. 09:30». Пусто, если времени нет или оно не разбирается.
 */
export function formatTime(iso: string | null | undefined, now: Date = new Date()): string {
  const d = parseTime(iso);
  if (!d) return '';
  const hm = hmFmt.format(d);
  const ago = daysAgo(d, now);
  if (ago === 0) return hm;
  if (ago === 1) return `вчера ${hm}`;
  return `${(d.getFullYear() === now.getFullYear() ? dayMonthFmt : dayMonthYearFmt).format(d)} ${hm}`;
}

/** Полные дата и время с секундами — для подсказки: «13 ноября 2026 г. в 14:05:07». */
export function formatFullTime(iso: string | null | undefined): string {
  const d = parseTime(iso);
  return d ? fullFmt.format(d) : '';
}

/** Подпись разделителя дней в ленте: «Сегодня», «Вчера», «11 ноября», «11 ноября 2025 г.». */
export function dayLabel(iso: string | null | undefined, now: Date = new Date()): string {
  const d = parseTime(iso);
  if (!d) return '';
  const ago = daysAgo(d, now);
  if (ago === 0) return 'Сегодня';
  if (ago === 1) return 'Вчера';
  return (d.getFullYear() === now.getFullYear() ? dayLongFmt : dayLongYearFmt).format(d);
}

/** Миллисекунды между двумя метками; null — какой-то нет. */
export function spanMs(from: string | null | undefined, to: string | null | undefined): number | null {
  const a = parseTime(from);
  const b = parseTime(to);
  return a && b ? Math.max(0, b.getTime() - a.getTime()) : null;
}

export function plural(n: number, one: string, few: string, many: string): string {
  const mod10 = n % 10;
  const mod100 = n % 100;
  if (mod10 === 1 && mod100 !== 11) return `${n} ${one}`;
  if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) return `${n} ${few}`;
  return `${n} ${many}`;
}

export function formatCost(usd: number): string {
  if (usd <= 0) return '$0';
  return usd < 0.01 ? '<$0.01' : `$${usd.toFixed(2)}`;
}

export function formatDuration(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} с`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} мин ${s % 60} с`;
  return `${Math.floor(m / 60)} ч ${m % 60} мин`;
}

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} Б`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} КБ`;
  return `${(bytes / 1024 / 1024).toFixed(1)} МБ`;
}

/** Короткие пометки о состоянии ветки для чипов. `local` — ветка своей доски: панель вливает её
 * локально, поэтому «не запушено» и «нет на origin» не показываются. */
export function branchChips(b: BranchState, local = false): { text: string; tone: 'ok' | 'warn' | 'muted' | 'accent' }[] {
  const chips: { text: string; tone: 'ok' | 'warn' | 'muted' | 'accent' }[] = [];
  if (b.isCurrent) chips.push({ text: 'открыта', tone: 'accent' });
  if (b.merged) {
    chips.push({ text: 'влита', tone: 'ok' });
    return chips;
  }
  chips.push(b.ahead ? { text: plural(b.ahead, 'коммит', 'коммита', 'коммитов'), tone: 'muted' } : { text: 'без коммитов', tone: 'muted' });
  if (b.dirty) chips.push({ text: `${plural(b.dirty, 'файл', 'файла', 'файлов')} не закоммичено`, tone: 'warn' });
  if (b.ahead && !local) {
    if (!b.onRemote) chips.push({ text: 'нет на origin', tone: 'warn' });
    else if (b.unpushed) chips.push({ text: `${b.unpushed} не запушено`, tone: 'warn' });
    else chips.push({ text: 'запушено', tone: 'ok' });
  }
  if (b.behind > 30) chips.push({ text: `отстаёт на ${b.behind}`, tone: 'warn' });
  return chips;
}

export function trackerTone(tracker: string | undefined): 'bug' | 'feature' | 'idea' | 'other' {
  if (!tracker) return 'other';
  if (/ошибка|дефект|баг/i.test(tracker)) return 'bug';
  if (/фича/i.test(tracker)) return 'feature';
  if (/идея/i.test(tracker)) return 'idea';
  return 'other';
}

export function isUrgent(priority: string | undefined): boolean {
  return priority === 'Высокий' || priority === 'Срочный' || priority === 'Немедленный';
}

/** Ссылки на ветку и создание MR в GitLab / GitHub. */
export function branchLinks(webUrl: string | null, branch: string, base: string) {
  if (!webUrl) return null;
  const target = base.replace(/^origin\//, '');
  const enc = encodeURIComponent(branch);
  if (webUrl.includes('github.com')) {
    return { tree: `${webUrl}/tree/${branch}`, newMr: `${webUrl}/compare/${target}...${branch}?expand=1` };
  }
  return {
    tree: `${webUrl}/-/tree/${branch}`,
    newMr: `${webUrl}/-/merge_requests/new?merge_request%5Bsource_branch%5D=${enc}&merge_request%5Btarget_branch%5D=${encodeURIComponent(target)}`,
  };
}

export function vscodeUrl(path: string): string {
  return `vscode://file/${path.replace(/\\/g, '/')}`;
}

const numFmt = new Intl.NumberFormat('ru', { maximumFractionDigits: 1 });

/** «950», «12,3 тыс.», «1,2 млн» токенов. */
export function formatTokens(n: number): string {
  if (n >= 1_000_000) return `${numFmt.format(n / 1_000_000)} млн`;
  if (n >= 10_000) return `${numFmt.format(n / 1000)} тыс.`;
  return Math.round(n).toLocaleString('ru');
}

/** Число без лишних нулей: капсы целыми, мелкие суммы — с нужной точностью. */
export function formatAmount(n: number): string {
  const digits = n === 0 ? 0 : Math.abs(n) < 0.01 ? 5 : Math.abs(n) < 1 ? 4 : Math.abs(n) < 100 ? 2 : 0;
  return n.toLocaleString('ru', { maximumFractionDigits: digits });
}

/** Расход BotHub: капсы, если пришли, иначе usage.cost. */
export function formatBothubSpend(
  t: { caps: number; withCaps: number; cost: number; withCost: number; requests: number },
  labels: { capsLabel: string; costLabel: string },
): string {
  if (t.withCaps > 0) return `${formatAmount(t.caps)} ${labels.capsLabel}`;
  if (t.withCost > 0) return `${formatAmount(t.cost)} (${labels.costLabel})`;
  if (t.requests > 0) return `${plural(t.requests, 'запрос', 'запроса', 'запросов')}, расход не пришёл`;
  return '—';
}
