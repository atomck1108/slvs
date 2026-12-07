/** Мастер первого запуска (`GET /api/setup`, `desk-server/src/tools_setup.rs`): типы и тексты. */

export type SetupTool = {
  key: string;
  label: string;
  found: boolean;
  path?: string | null;
  version?: string | null;
  hint: string;
};

export type SetupRun = { running: boolean; finished: boolean; ok?: boolean | null; lines: string[] };

export type SetupStatus = {
  os: string;
  canInstall: boolean;
  tools: SetupTool[];
  missing: string[];
  run: SetupRun;
};

/** Текст плашки «чего не хватает»: только там, где мастер ставит сам (Windows), и пока не идёт установка. */
export function setupBannerText(s: SetupStatus | null): string | null {
  if (!s?.canInstall || s.run.running || s.missing.length === 0) return null;
  const names = s.tools.filter((t) => !t.found).map((t) => t.label);
  return `Для работы панели не хватает: ${names.join(', ')}.`;
}

/** Строка состояния программы в списке. */
export function toolLine(t: SetupTool): string {
  if (!t.found) return 'нет';
  return t.version ? t.version : 'есть';
}
