/** Итог «Подключить» в карточке BotHub (Настройки → CLIProxy): одна строка, которую можно прислать. */

export interface ConnectResult {
  ok: boolean;
  providerAdded: boolean;
  prefix?: string;
  /** Сколько моделей отдал BotHub при проверке ключа. */
  upstream?: number;
  report: { added?: string[]; total?: number; upstream?: number; prefixFixed?: boolean };
  /** Моделей Bothub в выборе модели панели после подключения. */
  visible?: number | null;
  listError?: string | null;
  /** Итог одной строкой (сервер, `bothub_sync::finish`). */
  summary?: string;
  /** Подключено, но в выборе модели моделей нет. */
  warning?: boolean;
}

/** Строка итога: что сказал сервер, а без строки (старый сервер) — число моделей из отчёта. */
export function connectSummary(r: ConnectResult): { text: string; error: boolean } {
  if (r.summary) return { text: r.summary, error: Boolean(r.warning) };
  const n = r.report.total ?? 0;
  return {
    text: `${r.providerAdded ? 'Провайдер BotHub добавлен в CLIProxy' : 'Ключ BotHub обновлён'}, моделей в провайдере: ${n}.`,
    error: n === 0,
  };
}

/** Ошибка одной строкой с кодом шага (`bothub_sync::ConnectError`: `no-management-key`,
 * `bothub-rejected`, `cliproxy-stopped` …). */
export function connectError(message: string, code?: string): string {
  return code ? `${message} (код: ${code})` : message;
}
