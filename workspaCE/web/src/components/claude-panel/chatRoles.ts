// Чей чат открыт в панели и что из этого следует: шапка, план, «Куратор», очистка истории, выбор сессии.
// Без React — проверяется тестами (chatRoles.test.ts).
import type { BoardChats, ChatItem, SessionState, StoredSession } from '../../../../shared/types.ts';
import { chatPlanKey } from '../../agentPlan.ts';
import { t } from '../../i18n/index.ts';
import { showCuratorButton } from '../../taskChat.ts';

/** Что очищается: куратор, чат задачи доски или обычный чат задачи (Redmine, задачи проекта). */
export type ClearKind = 'curator' | 'task' | 'plain';

export interface RolesInput {
  projectId: string;
  taskKey: string | null;
  taskLabel: string | null;
  /** Чаты своей доски (только в общем чате проекта со своей доской). */
  boardChats: BoardChats | undefined;
  selected: string | null;
  /** Сессия, к которой относится показанная лента, и её состояние. */
  viewSid: string | null;
  state: SessionState | null;
  /** Есть переход к куратору (`onCurator` у панели). */
  canGoCurator: boolean;
  /** Список чатов контекста уже пришёл. */
  sessionsLoaded: boolean;
}

export interface Roles {
  boardMode: boolean;
  /** Открыт чат куратора своей доски (не чат задачи), в том числе закрытый. */
  curatorChat: boolean;
  /** Задача доски, чей чат открыт (`board:<id>` у сессии). */
  boardTaskId: string | null;
  boardTask: BoardChats['tasks'][number] | null;
  /** Подпись шапки для чата задачи доски. */
  boardTaskHead: string | null;
  onCurator: boolean;
  /** План над лентой: агента задачи. */
  planTaskId: string | null;
  curatorButton: boolean;
  /** План обычного чата (`board/chat_plan.rs`). */
  chatPlan: string | null;
  clearKind: ClearKind | null;
  /** Чат задачи открыли с карточки, а в списке чатов доски его ещё нет — перечитать список. */
  needSlots: boolean;
}

export function chatRoles(a: RolesInput): Roles {
  const boardChats = a.boardChats;
  const boardMode = Boolean(boardChats);
  const mine = a.viewSid === a.selected;
  const stateKey = mine ? (a.state?.taskKey ?? null) : null;
  // Куратор — только его сессия: живая по id из списка чатов доски или закрытая/перезапущенная с его
  // разговором. Другие чаты проекта (старый разговор из «Чатов проекта», координатор) — обычные.
  const cur = boardChats?.curator;
  const curatorSdk = cur?.sdkSessionId ?? null;
  const curatorSession =
    Boolean(a.selected) &&
    (a.selected === cur?.sessionId || (mine && curatorSdk !== null && (a.state?.sdkSessionId === curatorSdk || a.state?.rolledFrom === curatorSdk)));
  const curatorChat = boardMode && curatorSession && !stateKey?.startsWith('board:');
  const boardTaskId = stateKey?.startsWith('board:') ? stateKey.slice(6) : null;
  const boardTask = boardTaskId ? (boardChats?.tasks.find((t) => t.id === boardTaskId) ?? null) : null;
  // Подпись шапки для чата задачи: из списка чатов доски, а если он не грузится на этой странице
  // (`taskKey` задачи) — из подписи задачи от App («#111 · Название»): номер виден всегда.
  const boardTaskHead = boardTaskId
    ? boardTask
      ? `${boardTask.number ? `#${boardTask.number} ` : ''}${boardTask.title}`
      : (a.taskLabel ?? a.state?.title?.replace(/^(Задача|Task) · /, '') ?? '') // i18n-ok: prefix of the server chat title
    : null;
  // Чат ещё не выбран — в проекте со своей доской это куратор (`boardPick`).
  const onCurator = boardMode && !boardTaskId && (!a.selected || curatorSession);
  // План над лентой: агента задачи (открыт её чат или пустой чат задачи `board:<id>`), иначе куратора или чата.
  const planTaskId = boardTaskId ?? (a.taskKey?.startsWith('board:') ? a.taskKey.slice(6) : null);
  // «Куратор» — в любом чате задачи проекта со своей доской; у самого куратора кнопки нет.
  const curatorButton = showCuratorButton({
    board: a.canGoCurator,
    onCurator: onCurator || (boardMode && curatorChat),
    taskChat: a.taskKey !== null || Boolean(boardTaskId),
  });
  // Обычный чат (ассистент): свой план, как у куратора; ждём список чатов — у проекта со своей доской
  // общий чат проекта и есть куратор.
  const chatPlan = a.projectId && (a.taskKey !== null || a.sessionsLoaded) ? chatPlanKey(a.taskKey, boardMode) : null;
  const clearKind: ClearKind | null = boardTaskId ? 'task' : onCurator ? 'curator' : boardMode || a.taskKey !== null ? 'plain' : null;
  const needSlots = Boolean(boardTaskId && boardChats && !boardTask);
  return { boardMode, curatorChat, boardTaskId, boardTask, boardTaskHead, onCurator, planTaskId, curatorButton, chatPlan, clearKind, needSlots };
}

/** Чей чат — для подтверждения «Завершить сессию…». */
export function endWho(r: Pick<Roles, 'onCurator' | 'boardTaskId'>): 'curator' | 'task' | 'chat' {
  return r.onCurator ? 'curator' : r.boardTaskId ? 'task' : 'chat';
}

/** Что очищаем — подпись в диалоге «Очистить историю». */
export function clearTitle(r: Pick<Roles, 'onCurator' | 'boardTask'>, taskLabel: string | null): string {
  if (r.onCurator) return t('chat.roles.clearCurator');
  if (r.boardTask) return t('chat.roles.clearTask', { number: r.boardTask.number ? ` #${r.boardTask.number}` : '', title: r.boardTask.title });
  return taskLabel ?? t('chat.roles.clearChat');
}

/** Заголовок и подпись шапки панели. */
export function headTitle(r: Pick<Roles, 'onCurator' | 'boardTaskId' | 'boardTaskHead'>, agent: string, taskLabel: string | null): { title: string; sub: string } {
  if (r.onCurator) return { title: t('chat.roles.curator'), sub: t('chat.roles.curatorSub', { agent }) };
  if (r.boardTaskId) return { title: t('chat.roles.task'), sub: `${r.boardTaskHead ?? ''} · ${agent}` };
  return { title: agent, sub: taskLabel ?? t('chat.roles.generalChat') };
}

/**
 * Сессию перезапустили на другой модели с тем же разговором (`--resume`, переключение моделей через
 * границу подписки): закрытый чат переходит на живую сессию с тем же разговором.
 */
export function endedSuccessor(active: SessionState[] | undefined, state: SessionState | null, ended: boolean, selected: string | null): SessionState | undefined {
  const endedSdk = ended ? (state?.sdkSessionId ?? null) : null;
  if (!endedSdk) return undefined;
  return active?.find((s) => (s.sdkSessionId === endedSdk || s.rolledFrom === endedSdk) && s.id !== selected && s.status !== 'closed' && s.status !== 'error');
}

/**
 * Чат куратора без живой ленты: процесса нет (перезапуск панели, подъём ещё идёт, сессию закрыли) или
 * снимок поднятой сессии ещё не пришёл. Вместо пустого нового чата — хвост сохранённого разговора
 * куратора; возвращает его sdk, null — показывать обычную ленту или пустой чат.
 */
export function curatorTail(o: {
  board: BoardChats | undefined;
  selected: string | null;
  /** Лента открытой сессии пришла (снимок) или сервер этой сессии не знает. */
  feedReady: boolean;
  /** Сессия, которую панель только что подняла для куратора (список чатов о ней ещё не знает). */
  woken: string | null;
}): string | null {
  const sdk = o.board?.curator.sdkSessionId ?? null;
  if (!sdk) return null;
  if (!o.selected) return sdk;
  const curator = o.selected === o.board?.curator.sessionId || o.selected === o.woken;
  return curator && !o.feedReady ? sdk : null;
}

/** Последний разговор по задаче — продолжить его, а не начинать новый. */
export function latestStored(stored: StoredSession[] | undefined): StoredSession | undefined {
  return [...(stored ?? [])].sort((a, b) => (b.lastActiveAt ?? '').localeCompare(a.lastActiveAt ?? ''))[0];
}

/** Ход оборвался посреди вызова инструмента — можно «Продолжить». */
export function canContinue(last: ChatItem | undefined, status: SessionState['status'] | undefined): boolean {
  return last?.kind === 'result' && last.recover === 'continue' && status !== 'running';
}

/** Что делать с выбором сессии в проекте со своей доской (`undefined` — ничего). */
export type BoardPick = { forget: boolean; to: string | 'revive' | null };

/**
 * Проект со своей доской: чат ещё не выбран или запомненная сессия пропала — куратор проекта; разговор
 * куратора есть, а процесса нет — поднять его (`revive`, один раз на контекст).
 */
export function boardPick(o: {
  board: BoardChats;
  active: SessionState[] | undefined;
  choice: string | null | undefined;
  remembered: string | undefined;
  curatorStartedHere: boolean;
}): BoardPick | undefined {
  const known = new Set([o.board.curator.sessionId, ...o.board.tasks.map((t) => t.sessionId), ...(o.active ?? []).map((s) => s.id)].filter(Boolean));
  const stale = o.choice !== undefined && o.choice !== null && !known.has(o.choice) && o.remembered === o.choice;
  if (o.choice !== undefined && !stale) return undefined;
  if (o.board.curator.sessionId) return { forget: stale, to: o.board.curator.sessionId };
  if (o.board.curator.sdkSessionId && !o.curatorStartedHere) return { forget: stale, to: 'revive' };
  return { forget: stale, to: null };
}

/**
 * Обычный чат: не выбран или запомненная сессия уже закрыта — первая открытая, иначе продолжить
 * последний разговор (`resume`, если получится) или новый чат. `undefined` — ничего.
 * `autoEmpty` — пустой чат выбран не пользователем, а потому что открытых сессий не было (агент
 * задачи между фазами, сжатие): появилась открытая — переходим на неё, а не держим пустой чат.
 */
export function plainPick(o: { active: SessionState[]; choice: string | null | undefined; remembered: string | undefined; autoEmpty?: boolean }): { forget: boolean; to: string | 'resume' } | undefined {
  if (o.choice === null && o.autoEmpty && o.active[0]) return { forget: false, to: o.active[0].id };
  const lost = o.choice !== undefined && Boolean(o.remembered) && o.choice === o.remembered && !o.active.some((s) => s.id === o.choice);
  if (o.choice !== undefined && !lost) return undefined;
  return { forget: lost, to: o.active[0]?.id ?? 'resume' };
}
