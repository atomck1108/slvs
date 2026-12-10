/** Мастер первого запуска (`GET /api/setup`, `desk-server/src/tools_setup.rs`): типы и тексты. */
import { t } from './i18n/index.ts';

export type SetupTool = {
  key: string;
  label: string;
  found: boolean;
  path?: string | null;
  version?: string | null;
  hint: string;
  /** Мастер ставит сам на этой ОС. */
  installable: boolean;
  /** Без неё панель работает; в `missing` не входит. */
  optional: boolean;
};

export type SetupRun = { running: boolean; finished: boolean; ok?: boolean | null; lines: string[] };

export type SetupStatus = {
  os: string;
  canInstall: boolean;
  tools: SetupTool[];
  /** Недостающее обязательное. */
  missing: string[];
  /** Claude Code есть, но без входа: подсказка. */
  login?: string | null;
  /** Claude Code вошёл сам: подписка, учётные данные или ключ API в окружении. */
  claudeLogin?: boolean;
  /** CLIProxy отвечает. */
  proxyRunning?: boolean;
  run: SetupRun;
};

export type SetupBanner = {
  text: string;
  /** Кнопка «Поставить»: что-то из недостающего мастер ставит сам. */
  canInstall: boolean;
  /** Идёт установка. */
  running: boolean;
};

/** Плашка: идёт установка — её ход; не хватает обязательного — что и как поставить (на всех ОС). */
export function setupBanner(s: SetupStatus | null): SetupBanner | null {
  if (!s) return null;
  if (s.run.running) {
    const last = s.run.lines.at(-1);
    return { text: `${t('setup.tools.installing')}${last ? ` ${last}` : ''}`, canInstall: false, running: true };
  }
  const missing = s.tools.filter((x) => !x.found && !x.optional);
  if (missing.length === 0) return null;
  const names = missing.map((x) => x.label).join(', ');
  const manual = missing.filter((x) => !x.installable);
  const hints = manual.map((x) => `${x.label}: ${x.hint}`).join(' ');
  return {
    text: `${t('setup.tools.banner', { names })}${hints ? ` ${hints}` : ''}`,
    canInstall: missing.some((x) => x.installable),
    running: false,
  };
}

/** Строка состояния программы в списке. */
export function toolLine(tool: SetupTool): string {
  if (!tool.found) return t('setup.tools.no');
  return tool.version ? tool.version : t('setup.tools.yes');
}
