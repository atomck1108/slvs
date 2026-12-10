/**
 * Центр проблем (`GET /api/problems`, `desk-server/src/problems/`) и «Сообщить о проблеме»
 * (`GET /api/problems/report`): типы, все тексты и кнопки, сборка отчёта и ссылки на новый issue.
 * Сервер отдаёт только виды и данные — всё, что видит человек, здесь (под перевод интерфейса).
 */

import { diskSize } from './diskText.ts';
import { formatTime } from './format.ts';
import { t, tMap } from './i18n/index.ts';

export type ProblemLevel = 'error' | 'warn' | 'info';

export type Problem =
  | { kind: 'toolMissing'; key: string; label: string; hint: string; installable: boolean }
  | { kind: 'installing'; last?: string | null }
  | { kind: 'login' }
  | { kind: 'cliproxyDown' }
  | { kind: 'limit'; route: string; until?: string | null; fallback?: string | null; reason?: string | null }
  | { kind: 'diskLow'; free?: number | null; minFree: number }
  | { kind: 'update'; current: string; latest: string };

export type ProblemItem = Problem & { id: string; level: ProblemLevel };

export interface ProblemsResponse {
  items: ProblemItem[];
}

/** Данные отчёта: уже очищены сервером от личных данных. */
export interface ProblemReport {
  /** Зеркало `owner/repo`; `null` — сборка без него (только копирование). */
  repo: string | null;
  version: string;
  os: string;
  arch: string;
  build: string;
  items: ProblemItem[];
  log: string;
}

/** Кнопка пункта: запрос к серверу или переход. */
export type ProblemAction = { label: string; href: string } | { label: string; post: string; json?: unknown };

/** Тексты — геттеры: язык меняется на лету, значения не замерзают при первой загрузке модуля. */
export const PROBLEMS_TEXT = {
  get title() {
    return t('setup.problems.title');
  },
  chipTitle: (n: number) => (n ? t('setup.problems.chipCount', { n }) : t('setup.problems.chipNews')),
  get empty() {
    return t('setup.problems.empty');
  },
  get report() {
    return t('setup.problems.report');
  },
  get actionDone() {
    return t('setup.problems.actionDone');
  },
  get reportTitle() {
    return t('setup.problems.report');
  },
  get reportIntro() {
    return t('setup.problems.reportIntro');
  },
  get reportLoading() {
    return t('setup.problems.reportLoading');
  },
  get fieldTitle() {
    return t('setup.problems.fieldTitle');
  },
  get fieldBody() {
    return t('setup.problems.fieldBody');
  },
  get openIssue() {
    return t('setup.problems.openIssue');
  },
  get copyOnly() {
    return t('setup.problems.copyOnly');
  },
  get noRepo() {
    return t('setup.problems.noRepo');
  },
  get copiedHint() {
    return t('setup.problems.copiedHint');
  },
  get copied() {
    return t('setup.problems.copied');
  },
  get copyFailed() {
    return t('setup.problems.copyFailed');
  },
  get cancel() {
    return t('common.cancel');
  },
  get aboutTitle() {
    return t('setup.problems.aboutTitle');
  },
  get aboutVersion() {
    return t('setup.problems.aboutVersion');
  },
  get aboutBuild() {
    return t('setup.problems.aboutBuild');
  },
  get aboutSystem() {
    return t('setup.problems.aboutSystem');
  },
  get aboutReportHint() {
    return t('setup.problems.aboutReportHint');
  },
};

const BUILD = tMap({
  source: 'setup.problems.build.source',
  nsis: 'setup.problems.build.nsis',
  scoop: 'setup.problems.build.scoop',
  dmg: 'setup.problems.build.dmg',
  brew: 'setup.problems.build.brew',
  arch: 'setup.problems.build.arch',
  dev: 'setup.problems.build.dev',
  unknown: 'setup.problems.build.unknown',
}) as Record<string, string>;

export function buildLabel(key: string): string {
  return BUILD[key] ?? key;
}

function routeLabel(route: string): string {
  if (route.startsWith('model:')) return t('setup.problems.route.model', { name: route.slice(6) });
  if (route === 'other') return t('setup.problems.route.other');
  return { claude: 'Claude', cursor: 'Cursor', bothub: 'BotHub' }[route] ?? route;
}

/** Заголовок пункта. */
export function problemTitle(p: Problem): string {
  switch (p.kind) {
    case 'toolMissing':
      return t('setup.problems.t.toolMissing', { label: p.label });
    case 'installing':
      return t('setup.problems.t.installing');
    case 'login':
      return t('setup.problems.t.login');
    case 'cliproxyDown':
      return t('setup.problems.t.cliproxyDown');
    case 'limit':
      return t('setup.problems.t.limit', { route: routeLabel(p.route) });
    case 'diskLow':
      return t('setup.problems.t.diskLow');
    case 'update':
      return t('setup.problems.t.update', { latest: p.latest });
  }
}

/** Пояснение: что не так и как починить. */
export function problemDetail(p: Problem, now: Date = new Date()): string {
  switch (p.kind) {
    case 'toolMissing':
      return p.installable ? t('setup.problems.d.toolInstallable', { hint: p.hint }) : p.hint;
    case 'installing':
      return p.last ?? '';
    case 'login':
      return t('setup.problems.d.login');
    case 'cliproxyDown':
      return t('setup.problems.d.cliproxyDown');
    case 'limit': {
      const until = p.until ? t('setup.problems.d.until', { time: formatTime(p.until, now) }) : t('setup.problems.d.untilReset');
      const fb = p.fallback ? t('setup.problems.d.fallback', { model: p.fallback }) : t('setup.problems.d.noFallback');
      const why = p.reason ? ` (${p.reason})` : '';
      return t('setup.problems.d.limit', { until, why, fb });
    }
    case 'diskLow':
      return t('setup.problems.d.diskLow', { free: diskSize(p.free), min: diskSize(p.minFree) });
    case 'update':
      return t('setup.problems.d.update', { current: p.current });
  }
}

/** Главная кнопка пункта. */
export function problemAction(p: Problem): ProblemAction | null {
  switch (p.kind) {
    case 'toolMissing':
      return p.installable ? { label: t('setup.problems.a.install'), post: '/api/setup/install' } : { label: t('setup.problems.a.howInstall'), href: '#/p/_setup/settings' };
    case 'installing':
      return { label: t('setup.problems.a.progress'), href: '#/p/_setup/settings' };
    case 'login':
      return { label: t('setup.problems.a.cliproxy'), href: '#/p/_cliproxy/settings' };
    case 'cliproxyDown':
      return { label: t('setup.problems.a.restart'), post: '/api/cliproxy/admin/service', json: { action: 'restart' } };
    case 'limit':
      return p.route !== 'claude' ? { label: t('setup.problems.a.failover'), href: '#/p/_failover/settings' } : { label: t('setup.problems.a.limits'), href: '#/limits' };
    case 'diskLow':
      return { label: t('setup.problems.a.disk'), href: '#/p/_disk/settings' };
    case 'update':
      return { label: t('setup.problems.a.about'), href: '#/p/_about/settings' };
  }
}

/** Вторая кнопка — туда, где чинят руками. */
export function problemLink(p: Problem): ProblemAction | null {
  switch (p.kind) {
    case 'toolMissing':
      return p.installable ? { label: t('setup.problems.a.programs'), href: '#/p/_setup/settings' } : null;
    case 'cliproxyDown':
      return { label: t('setup.problems.a.cliproxySettings'), href: '#/p/_cliproxy/settings' };
    case 'limit':
      return p.route === 'claude' ? null : { label: t('setup.problems.a.limits'), href: '#/limits' };
    default:
      return null;
  }
}

/** Индикатор в шапке: `null` — не показывать; число — только ошибки и предупреждения. */
export function indicator(items: ProblemItem[] | null | undefined): { count: number; level: ProblemLevel } | null {
  if (!items?.length) return null;
  const count = items.filter((i) => i.level !== 'info').length;
  const level: ProblemLevel = items.some((i) => i.level === 'error') ? 'error' : count ? 'warn' : 'info';
  return { count, level };
}

// ---------- отчёт ----------

const LEVEL_MARK = tMap({ error: 'setup.problems.level.error', warn: 'setup.problems.level.warn', info: 'setup.problems.level.info' });

export function reportTitle(r: ProblemReport): string {
  const first = r.items.find((i) => i.level !== 'info');
  return first ? t('setup.problems.report.title', { title: problemTitle(first), version: r.version }) : t('setup.problems.report.titleDefault', { version: r.version });
}

function envLines(r: ProblemReport): string[] {
  return [
    `### ${t('setup.problems.report.env')}`,
    '',
    t('setup.problems.report.version', { v: r.version }),
    t('setup.problems.report.os', { os: r.os, arch: r.arch }),
    t('setup.problems.report.build', { label: buildLabel(r.build), build: r.build }),
  ];
}

function problemLines(r: ProblemReport, now: Date): string[] {
  const lines = r.items.map((i) => `- [${LEVEL_MARK[i.level]}] ${problemTitle(i)}: ${problemDetail(i, now)}`);
  return [`### ${t('setup.problems.report.center')}`, '', ...(lines.length ? lines : [t('setup.problems.report.none')]), ''];
}

const what = () => [`### ${t('setup.problems.report.what')}`, '', t('setup.problems.report.whatHint'), ''];

/** Полный текст issue: описание, окружение, проблемы, хвост журнала. */
export function reportBody(r: ProblemReport, now: Date = new Date()): string {
  const log = r.log.trim();
  const logBlock = log
    ? [`<details><summary>${t('setup.problems.report.logSummary')}</summary>`, '', '```text', log.replace(/```/g, "'''"), '```', '', '</details>']
    : [t('setup.problems.report.logEmpty')];
  return [...what(), ...envLines(r), '', ...problemLines(r, now), ...logBlock, ''].join('\n');
}

/** Не длиннее — ссылка на новый issue (у GitHub предел около 8 КБ). */
export const ISSUE_URL_MAX = 7000;

export function issueUrl(repo: string, title: string, body: string): string {
  return `https://github.com/${repo}/issues/new?title=${encodeURIComponent(title)}&body=${encodeURIComponent(body)}`;
}

/** Краткое тело для ссылки, когда полный текст слишком длинный: начало текста и просьба вставить полный. */
export function shortBody(body: string): string {
  const head = body.split(`### ${t('setup.problems.report.center')}`)[0].trim().slice(0, 1500);
  return `${head}\n\n${t('setup.problems.report.paste')}\n`;
}

/**
 * Куда вести: полный текст в ссылке, а если длинно — краткий, и полный в буфер (`copy`).
 * Без зеркала ссылки нет — только буфер.
 */
export function issueLink(repo: string | null, title: string, body: string, max = ISSUE_URL_MAX): { url: string | null; copy: boolean } {
  if (!repo) return { url: null, copy: true };
  const full = issueUrl(repo, title, body);
  if (full.length <= max) return { url: full, copy: false };
  let short = issueUrl(repo, title, shortBody(body));
  if (short.length > max) short = issueUrl(repo, title.slice(0, 200), shortBody(''));
  return { url: short, copy: true };
}
