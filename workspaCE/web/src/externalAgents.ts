/** Внешние агенты (Claude Code или Codex из терминала): MCP доски по токену (`desk-server/src/board/external.rs`). */
import { tMap, t } from './i18n/index.ts';

export type ExternalScope = 'read' | 'manage';

export interface ExternalToken {
  id: string;
  name: string;
  scope: ExternalScope;
  /** Маска токена: `slvs_ext_ab12…`. */
  hint: string;
  createdAt: string;
  lastUsedAt: string | null;
  /** Допущенные проекты; пусто — все. */
  projects: string[];
}

export interface ExternalStatus {
  tokens: ExternalToken[];
  allowRemote: boolean;
  /** Адрес MCP на этом ПК: `http://127.0.0.1:<порт>/mcp/external`. */
  url: string;
  remoteEnabled: boolean;
  remoteUrls: string[];
  projects: { id: string; name: string }[];
  /** Только в ответе на создание: сам токен показывается один раз. */
  created?: { token: string; item: ExternalToken };
}

export const SCOPE_LABEL: Record<ExternalScope, string> = tMap({ read: 'integrations.external.scopeRead', manage: 'integrations.external.scopeManage' });

/** Готовая команда для терминала. */
export function mcpAddCommand(url: string, token: string, name = 'slvs'): string {
  return `claude mcp add --transport http ${name} ${url} --header "Authorization: Bearer ${token}"`;
}

/** Имя токена из источника задачи (`external:<имя>`), иначе `null`. */
export function externalSource(source: string | null | undefined): string | null {
  if (!source || !source.startsWith('external:')) return null;
  return source.slice('external:'.length) || null;
}

/** Подпись допущенных проектов: «все проекты» или имена через запятую. */
export function projectsLabel(ids: string[], projects: { id: string; name: string }[]): string {
  if (!ids.length) return t('integrations.external.allProjects');
  return ids.map((id) => projects.find((p) => p.id === id)?.name ?? id).join(', ');
}
