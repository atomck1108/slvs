/** Мастер первого запуска (`GET /api/setup`, `desk-server/src/tools_setup.rs`): типы и тексты. */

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
    return { text: `Ставлю недостающее…${last ? ` ${last}` : ''}`, canInstall: false, running: true };
  }
  const missing = s.tools.filter((t) => !t.found && !t.optional);
  if (missing.length === 0) return null;
  const names = missing.map((t) => t.label).join(', ');
  const manual = missing.filter((t) => !t.installable);
  const hints = manual.map((t) => `${t.label}: ${t.hint}`).join(' ');
  return {
    text: `Для работы панели не хватает: ${names}.${hints ? ` ${hints}` : ''}`,
    canInstall: missing.some((t) => t.installable),
    running: false,
  };
}

/** Строка состояния программы в списке. */
export function toolLine(t: SetupTool): string {
  if (!t.found) return 'нет';
  return t.version ? t.version : 'есть';
}
