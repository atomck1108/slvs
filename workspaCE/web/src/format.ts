import { dateFormat, fmtNumber, relativeFormat, t, t as tr, tMap } from './i18n/index.ts';
import type { BranchState, PermissionModeName, Stage, StepState } from '../../shared/types.ts';

export const STAGE_LABEL: Record<Stage, string> = tMap({
  dev: 'common.stage.dev',
  review: 'common.stage.review',
  test: 'common.stage.test',
  new: 'common.stage.new',
  deploy: 'common.stage.deploy',
  done: 'common.stage.done',
});

export const STAGE_ORDER: Stage[] = ['dev', 'review', 'test', 'new', 'deploy', 'done'];

export const STEP_SYMBOL: Record<StepState, string> = tMap({
  done: 'common.step.done',
  partial: 'common.step.partial',
  todo: 'common.step.todo',
  skip: 'common.step.skip',
});

export const MODE_LABEL: Record<string, string> = tMap({
  '': 'common.mode.fromSettings',
  default: 'common.mode.ask',
  acceptEdits: 'common.mode.acceptEdits',
  auto: 'common.mode.auto',
  plan: 'common.mode.plan',
});

export const SELECTABLE_MODES: (PermissionModeName | '')[] = ['', 'default', 'acceptEdits', 'auto', 'plan'];

/** Подписи режима в строке управления чата: короткие, чтобы селект помещался целиком и на телефоне. */
export const MODE_SHORT: Record<string, string> = tMap({
  '': 'common.modeShort.fromSettings',
  default: 'common.mode.ask',
  acceptEdits: 'common.modeShort.acceptEdits',
  auto: 'common.mode.auto',
  plan: 'common.mode.plan',
});


export function modeLabel(mode: string | null | undefined): string {
  if (!mode) return MODE_LABEL[''];
  return MODE_LABEL[mode] ?? mode;
}

export function relativeTime(iso: string | null | undefined): string {
  if (!iso) return '';
  const date = new Date(iso);
  const diff = (date.getTime() - Date.now()) / 1000;
  const abs = Math.abs(diff);
  if (abs < 60) return t('common.justNow');
  if (abs < 3600) return relativeFormat().format(Math.round(diff / 60), 'minute');
  if (abs < 86400) return relativeFormat().format(Math.round(diff / 3600), 'hour');
  if (abs < 86400 * 7) return relativeFormat().format(Math.round(diff / 86400), 'day');
  return dateFormat({ day: 'numeric', month: 'short' }).format(date);
}

export function dateTime(iso: string | null | undefined): string {
  return iso ? dateFormat({ day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }).format(new Date(iso)) : '';
}

// ---------- время в ленте: абсолютное местное, без «N мин назад» ----------

const HM: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit' };
const DAY_MONTH: Intl.DateTimeFormatOptions = { day: 'numeric', month: 'short' };
const DAY_MONTH_YEAR: Intl.DateTimeFormatOptions = { day: 'numeric', month: 'short', year: 'numeric' };
const DAY_LONG: Intl.DateTimeFormatOptions = { day: 'numeric', month: 'long' };
const DAY_LONG_YEAR: Intl.DateTimeFormatOptions = { day: 'numeric', month: 'long', year: 'numeric' };
const FULL: Intl.DateTimeFormatOptions = { ...DAY_LONG_YEAR, hour: '2-digit', minute: '2-digit', second: '2-digit' };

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
  const hm = dateFormat(HM).format(d);
  const ago = daysAgo(d, now);
  if (ago === 0) return hm;
  if (ago === 1) return t('common.yesterdayAt', { time: hm });
  return `${dateFormat(d.getFullYear() === now.getFullYear() ? DAY_MONTH : DAY_MONTH_YEAR).format(d)} ${hm}`;
}

/** Полные дата и время с секундами — для подсказки: «13 ноября 2026 г. в 14:05:07». */
export function formatFullTime(iso: string | null | undefined): string {
  const d = parseTime(iso);
  return d ? dateFormat(FULL).format(d) : '';
}

/** Подпись разделителя дней в ленте: «Сегодня», «Вчера», «11 ноября», «11 ноября 2025 г.». */
export function dayLabel(iso: string | null | undefined, now: Date = new Date()): string {
  const d = parseTime(iso);
  if (!d) return '';
  const ago = daysAgo(d, now);
  if (ago === 0) return t('common.today');
  if (ago === 1) return t('common.yesterday');
  return dateFormat(d.getFullYear() === now.getFullYear() ? DAY_LONG : DAY_LONG_YEAR).format(d);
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
  if (s < 60) return t('common.dur.s', { s });
  const m = Math.floor(s / 60);
  if (m < 60) return t('common.dur.ms', { m, s: s % 60 });
  return t('common.dur.hm', { h: Math.floor(m / 60), m: m % 60 });
}

export function formatSize(bytes: number): string {
  if (bytes < 1024) return t('common.size.b', { n: bytes });
  if (bytes < 1024 * 1024) return t('common.size.kb', { n: Math.round(bytes / 1024) });
  return t('common.size.mb', { n: fmtNumber(bytes / 1024 / 1024, { minimumFractionDigits: 1, maximumFractionDigits: 1 }) });
}

/** Короткие пометки о состоянии ветки для чипов. `local` — ветка своей доски: панель вливает её
 * локально, поэтому «не запушено» и «нет на origin» не показываются. */
export function branchChips(b: BranchState, local = false): { text: string; tone: 'ok' | 'warn' | 'muted' | 'accent' }[] {
  const chips: { text: string; tone: 'ok' | 'warn' | 'muted' | 'accent' }[] = [];
  if (b.isCurrent) chips.push({ text: t('common.branch.open'), tone: 'accent' });
  if (b.merged) {
    chips.push({ text: t('common.branch.merged'), tone: 'ok' });
    return chips;
  }
  chips.push(b.ahead ? { text: t('common.branch.commits', { n: b.ahead }), tone: 'muted' } : { text: t('common.branch.noCommits'), tone: 'muted' });
  if (b.dirty) chips.push({ text: t('common.branch.dirty', { n: b.dirty }), tone: 'warn' });
  if (b.ahead && !local) {
    if (!b.onRemote) chips.push({ text: t('common.branch.notOnOrigin'), tone: 'warn' });
    else if (b.unpushed) chips.push({ text: t('common.branch.unpushed', { n: b.unpushed }), tone: 'warn' });
    else chips.push({ text: t('common.branch.pushed'), tone: 'ok' });
  }
  if (b.behind > 30) chips.push({ text: t('common.branch.behind', { n: b.behind }), tone: 'warn' });
  return chips;
}

export function trackerTone(tracker: string | undefined): 'bug' | 'feature' | 'idea' | 'other' {
  if (!tracker) return 'other';
  // Названия трекеров приходят из Redmine как есть (на языке Redmine).
  if (/ошибка|дефект|баг|bug|defect/i.test(tracker)) return 'bug'; // i18n-ok
  if (/фича|feature/i.test(tracker)) return 'feature'; // i18n-ok
  if (/идея|idea/i.test(tracker)) return 'idea'; // i18n-ok
  return 'other';
}

export function isUrgent(priority: string | undefined): boolean {
  // Приоритеты Redmine — данные, а не подписи панели.
  return /^(Высокий|Срочный|Немедленный|High|Urgent|Immediate)$/.test(priority ?? ''); // i18n-ok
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

/** «950», «12,3 тыс.», «1,2 млн» токенов (en: «12.3K», «1.2M»). */
export function formatTokens(n: number): string {
  const one = (x: number) => fmtNumber(x, { maximumFractionDigits: 1 });
  if (n >= 1_000_000) return t('common.num.million', { n: one(n / 1_000_000) });
  if (n >= 10_000) return t('common.num.thousand', { n: one(n / 1000) });
  return fmtNumber(Math.round(n));
}

/** Число без лишних нулей: капсы целыми, мелкие суммы — с нужной точностью. */
export function formatAmount(n: number): string {
  const digits = n === 0 ? 0 : Math.abs(n) < 0.01 ? 5 : Math.abs(n) < 1 ? 4 : Math.abs(n) < 100 ? 2 : 0;
  return fmtNumber(n, { maximumFractionDigits: digits });
}

/** Расход BotHub: капсы, если пришли, иначе usage.cost. */
export function formatBothubSpend(
  t: { caps: number; withCaps: number; cost: number; withCost: number; requests: number },
  labels: { capsLabel: string; costLabel: string },
): string {
  if (t.withCaps > 0) return `${formatAmount(t.caps)} ${labels.capsLabel}`;
  if (t.withCost > 0) return `${formatAmount(t.cost)} (${labels.costLabel})`;
  if (t.requests > 0) return tr('common.bothubNoSpend', { n: t.requests });
  return '—';
}
