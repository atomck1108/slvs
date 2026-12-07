// Чат агента задачи доски: один вход для карточки на доске, страницы задачи и иконки Claude в шапке.
// Сервер решает, что открыть: живую сессию задачи, продолжение прежнего разговора или новый чат
// именно этой задачи (`POST /api/p/:pid/board/tasks/:id/session`, `board/engine.rs`).
import type { AgtxTask, SessionState, StoredSession } from '../../shared/types.ts';
import { api } from './api.ts';

export function taskSessionUrl(projectId: string, taskId: string): string {
  return `/api/p/${encodeURIComponent(projectId)}/board/tasks/${encodeURIComponent(taskId)}/session`;
}

/** Прежний разговор агента задачи в Done: сервер ничего не запускает, панель показывает его для чтения. */
export interface FinishedTaskChat {
  project: string;
  /** id задачи на доске: «Продолжить разговор» шлёт его с `continue`. */
  task: string;
  number: number;
  stored: StoredSession;
}

/**
 * Задача в Backlog, которая ещё не запускалась: сервер ничего не поднимает (ни фазы, ни worktree),
 * панель показывает пустой чат этой задачи — её агента поднимет первое сообщение.
 */
export interface DraftTaskChat {
  project: string;
  task: string;
  number: number;
  title: string;
}

type SessionReply = SessionState | Omit<FinishedTaskChat, 'project'> | (Omit<DraftTaskChat, 'project'> & { draft: true });

export function isFinishedReply(r: SessionReply): r is Omit<FinishedTaskChat, 'project'> {
  return 'stored' in r && Boolean(r.stored);
}

export function isDraftReply(r: SessionReply): r is Omit<DraftTaskChat, 'project'> & { draft: true } {
  return 'draft' in r && r.draft === true;
}

/** Ключ чата задачи доски (`board:<id>`) — им панель открывает чат задачи, у которой ещё нет сессии. */
export function boardChatKey(boardTaskId: string): string {
  return `board:${boardTaskId}`;
}

const finishedViewers = new Set<(chat: FinishedTaskChat) => void>();

const draftViewers = new Set<(chat: DraftTaskChat) => void>();

/** Кто открывает пустой чат задачи из Backlog (панель в `app/useChatRouting.ts`). Возвращает отписку. */
export function onDraftTaskChat(show: (chat: DraftTaskChat) => void): () => void {
  draftViewers.add(show);
  return () => {
    draftViewers.delete(show);
  };
}

/** Кто показывает прежний разговор задачи (читалка в `App.tsx`, подписка в `app/useChatRouting.ts`). Возвращает отписку. */
export function onFinishedTaskChat(show: (chat: FinishedTaskChat) => void): () => void {
  finishedViewers.add(show);
  return () => {
    finishedViewers.delete(show);
  };
}

/**
 * Открыть чат агента задачи доски. Номер задачи («12») тоже годится: сервер находит задачу и по нему.
 * Живая сессия или задача в работе — `SessionState`. Задача в Done — её прежний разговор открывается
 * в читалке (без worktree, прогрева и нового разговора), ответ `null`: открывать в панели нечего.
 * Задача в Backlog без разговора — пустой чат задачи в панели (ничего не запускается), тоже `null`.
 * `resume` — продолжить разговор агента по-настоящему («Продолжить разговор» в читалке).
 */
export async function openTaskChat(projectId: string, taskId: string, resume = false): Promise<SessionState | null> {
  const r = await api<SessionReply>(taskSessionUrl(projectId, taskId), { json: resume ? { continue: true } : {} });
  if (isDraftReply(r)) {
    const chat = { project: projectId, task: r.task, number: r.number, title: r.title };
    draftViewers.forEach((show) => show(chat));
    return null;
  }
  if (!isFinishedReply(r)) return r;
  const chat = { ...r, project: projectId };
  finishedViewers.forEach((show) => show(chat));
  return null;
}

/**
 * Ссылка «#12» из текста чата (`#/p/<проект>/board?task=<номер>`, `mdLinks.ts`) → проект и номер.
 * Нажатие на неё открывает чат этой задачи, а не доску с подсвеченной карточкой.
 */
export function taskLinkTarget(href: string | null | undefined): { project: string; number: string } | null {
  const m = /^#\/p\/([^/?#]+)\/board\?task=(\d+)$/.exec(href ?? '');
  return m ? { project: decodeURIComponent(m[1]), number: m[2] } : null;
}

export type HeaderChatAction = { kind: 'hide' } | { kind: 'task'; taskId: string } | { kind: 'project' };

/**
 * Что делает иконка Claude в шапке. Панель открыта — повторное нажатие её скрывает. На странице
 * задачи своей доски (`page: 'work'`) открывается чат этой задачи — тот же, что у кнопки «Чат»
 * в карточке (сервер поднимает закрытую сессию агента). Везде ещё — чат места: куратор проекта
 * или чат задачи Redmine на её странице.
 */
export function headerChatAction(open: boolean, page: string, boardTaskId: string | null | undefined): HeaderChatAction {
  if (open) return { kind: 'hide' };
  if (page !== 'work' || !boardTaskId) return { kind: 'project' };
  return { kind: 'task', taskId: boardTaskId };
}

const BOARD_ORDER: AgtxTask['status'][] = ['running', 'review', 'planning', 'backlog', 'done'];

/** Задачи доски без Redmine: сначала в работе, Done — в конце. */
export function boardOnlyTasks<T extends Pick<AgtxTask, 'redmine' | 'number' | 'title' | 'status'>>(tasks: T[] | null | undefined, query: string): T[] {
  const q = query.trim().toLowerCase();
  return (tasks ?? [])
    .filter((t) => !t.redmine)
    .filter((t) => !q || `#${t.number ?? ''} ${t.title}`.toLowerCase().includes(q))
    .sort((a, b) => BOARD_ORDER.indexOf(a.status) - BOARD_ORDER.indexOf(b.status) || (a.number ?? 0) - (b.number ?? 0));
}

/**
 * Какой чат в панели: `page` — чат места (страница задачи — её чат, остальные страницы — чат
 * проекта/куратор); иначе `key` — ключ чата задачи (`board:<id>`, номер Redmine) или `null` — чат
 * проекта поверх страницы задачи (переход «к куратору»). `session` — какую сессию открыть.
 */
export interface ChatEntry {
  project: string;
  page: boolean;
  key: string | null;
  session: string | null;
  /** Подпись чата задачи в шапке панели («#12 · Название»). */
  label?: string | null;
}

/** Поле записи истории с открытым чатом (`navHistory.ts` снимает его с записей страниц). */
export const CHAT_FIELD = 'slvsChat';

/** Чат, записанный в запись истории (переход «к куратору» и обратно), или `null`. */
export function chatEntryOf(state: unknown): ChatEntry | null {
  const e = (state as Record<string, unknown> | null | undefined)?.[CHAT_FIELD] as Partial<ChatEntry> | undefined;
  if (!e || typeof e !== 'object' || typeof e.project !== 'string') return null;
  return {
    project: e.project,
    page: e.page === true,
    key: typeof e.key === 'string' ? e.key : null,
    session: typeof e.session === 'string' ? e.session : null,
    label: typeof e.label === 'string' ? e.label : null,
  };
}

/** Запись истории с чатом; чужие поля записи (глубина панели на телефоне) не теряются. */
export function withChatEntry(state: unknown, entry: ChatEntry): Record<string, unknown> {
  return { ...(state && typeof state === 'object' ? (state as Record<string, unknown>) : {}), [CHAT_FIELD]: entry };
}

/**
 * Переход из чата задачи к куратору: в текущую запись истории — откуда ушли (чат задачи и его
 * сессия), в новую — чат проекта с сессией куратора. «Назад» возвращает в чат задачи.
 */
export function curatorJump(from: ChatEntry, curatorSession: string): { back: ChatEntry; to: ChatEntry } {
  return { back: from, to: { project: from.project, page: false, key: null, session: curatorSession } };
}

/**
 * Кнопка «Куратор» в панели: у проекта своя доска, открыт не куратор, а чат задачи (агент задачи,
 * чат страницы задачи, пустой чат задачи из Backlog).
 */
export function showCuratorButton(o: { board: boolean; onCurator: boolean; taskChat: boolean }): boolean {
  return o.board && !o.onCurator && o.taskChat;
}
