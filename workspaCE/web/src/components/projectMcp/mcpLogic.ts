import { t } from '../../i18n/index.ts';
import type { ProjectMcpServer, SecurityVerdict, SkillChange } from '../../../../shared/types.ts';

/** Блокирует одобрение без причины (как на сервере: HIGH, без проверки, ошибка сканера). */
export function blocking(v: SecurityVerdict | null): boolean {
  return !!v && (v.status === 'high' || v.status === 'unchecked' || v.status === 'error');
}

/** «a, b,, c» → ['a', 'b', 'c']. */
export function parseTools(text: string): string[] {
  return text
    .split(',')
    .map((x) => x.trim())
    .filter(Boolean);
}

/**
 * Цвет кнопки «MCP»: ждёт решения или ошибка сервера — красным; сервер без ключей (`needs_env`) —
 * «не подключено», серым; список ещё не пришёл — нейтральный.
 */
export function buttonTone(pending: number, statuses: ProjectMcpServer['status'][] | undefined): 'bad' | 'off' | 'ok' | 'unknown' {
  if (pending > 0 || statuses?.includes('error')) return 'bad';
  if (statuses?.includes('needs_env')) return 'off';
  return statuses ? 'ok' : 'unknown';
}

/** Откуда скилл: git (адрес, путь, короткий коммит), папка на диске или «свой». */
export function skillSourceText(src: SkillChange['source']): string {
  if (src.kind === 'git') return `${src.url ?? ''} ${src.path ?? ''} ${src.commit?.slice(0, 7) ?? ''}`;
  return src.kind === 'local' ? (src.path ?? '') : t('integrations.mcpLogic.own');
}

/** Тело запроса «добавить скилл»: путь с «/» — папка на диске, иначе git-адрес; пустые поля не шлём. */
export function skillAddBody(f: { url: string; path: string; ref: string; name: string }): Record<string, unknown> {
  const name = f.name.trim() || undefined;
  const url = f.url.trim();
  if (f.url.startsWith('/')) return { local_path: url, name };
  return { git_url: url, path: f.path.trim() || undefined, ref: f.ref.trim() || undefined, name };
}
