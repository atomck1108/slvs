import { createContext, useContext } from 'react';
import type { AppStatus, RepoInfo } from '../../shared/types.ts';
import { t } from './i18n/index.ts';

export type ToastTone = 'info' | 'ok' | 'error';

export interface DeskContextValue {
  status: AppStatus | null;
  repos: Map<string, RepoInfo>;
  repoNames: Set<string>;
  vaultName: string;
  notify: (text: string, tone?: ToastTone) => void;
  /** Отправить запрос Claude в панели задачи текущего проекта (или в общий чат при null). */
  askClaude: (taskKey: string | number | null, text: string) => void;
  /** Открыть сессию (чат задачи доски, куратора) в панели Claude. */
  openSession: (sessionId: string) => void;
  /**
   * Открыть чат задачи в панели справа — один на задачу, из любого места (карточка, строка, страница).
   * Задача доски — по id или номеру; задача Redmine — по номеру; задача проекта — по ключу страницы.
   */
  openTaskChat: (target: TaskChatTarget) => void;
  /** Открыть сохранённый чат (раздел «Чаты» в настройках). `false` — продолжить нельзя, только прочитать. */
  openStoredChat: (project: string, taskKey: string | null, sdkSessionId: string) => Promise<boolean>;
  /** Перечитать `/api/status` (например, после подключения BotHub флаг `bothub` меняется). */
  reloadStatus: () => void;
}

/** Какая задача: своей доски (id или номер), Redmine (номер) или задача проекта (ключ страницы). */
export type TaskChatTarget = { project: string; label?: string | null } & ({ board: string } | { redmine: number } | { key: string });

export const DeskContext = createContext<DeskContextValue>({
  status: null,
  repos: new Map(),
  repoNames: new Set(),
  vaultName: 'S.L.V.S.',
  notify: () => {},
  askClaude: () => {},
  openSession: () => {},
  openTaskChat: () => {},
  openStoredChat: async () => false,
  reloadStatus: () => {},
});

export function useDesk(): DeskContextValue {
  return useContext(DeskContext);
}

/** Провайдер моделей BotHub подключён у этой установки (`/api/status` → `bothub`). Нет — ни карточек, ни подписей о нём: чистая установка. */
export function useBothub(): boolean {
  return useContext(DeskContext).status?.bothub === true;
}

/** То, что нужно Markdown для ссылок. Отдельно от DeskContext: тот меняется с каждой перезагрузкой
 * репозиториев, и вся лента чата перерисовывала бы markdown заново. */
export interface LinkContextValue {
  vaultName: string;
  repoNames: Set<string>;
  /** Проект, чья доска открывается по «#12» в чате. */
  boardProject?: string;
  /** «#12» в тексте: открыть чат этой задачи (проект, номер). Без него ссылка ведёт на доску. */
  openTaskChat?: (project: string, number: string) => void;
}

export const LinkContext = createContext<LinkContextValue>({ vaultName: 'S.L.V.S.', repoNames: new Set() });

export function useLinks(): LinkContextValue {
  return useContext(LinkContext);
}

/** Сокращает абсолютные пути до «client/src/…» и «Obsidian: Задачи/…». */
export function shortPath(value: string, status: AppStatus | null): string {
  if (!status) return value;
  const norm = (p: string) => p.replace(/\\/g, '/').toLowerCase();
  const v = value.replace(/\\/g, '/');
  const root = norm(status.git.root);
  const vault = norm(status.obsidian.path);
  const harness = status.harness.path ? norm(status.harness.path) : null;
  if (harness && norm(v).startsWith(`${harness}/`)) return t('setup.desk.harness', { path: v.slice(harness.length + 1) });
  if (norm(v).startsWith(`${root}/`)) return v.slice(root.length + 1);
  if (norm(v).startsWith(`${vault}/`)) return `Obsidian: ${v.slice(vault.length + 1)}`;
  return v;
}

export async function copyText(text: string, notify: DeskContextValue['notify']) {
  try {
    await navigator.clipboard.writeText(text);
    notify(t('setup.desk.copied', { text }), 'ok');
  } catch {
    notify(t('setup.desk.copyFailed'), 'error');
  }
}
