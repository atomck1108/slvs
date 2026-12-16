// Типы API: сессии Claude, лента чата, события панели. Все импортируются через shared/types.ts.

import type { Approval, ApprovalBy, ApprovalState } from './approvals.ts';
import type { AgtxStatus } from './board.ts';

export type PermissionModeName = 'default' | 'acceptEdits' | 'bypassPermissions' | 'plan' | 'dontAsk' | 'auto';

export type SessionStatus = 'starting' | 'idle' | 'running' | 'waiting' | 'closed' | 'error';

export interface SessionState {
  id: string;
  sdkSessionId: string | null;
  projectId: string;
  /** Ключ задачи: номер Redmine у Bothub, «agtx:…», «issue:12», «bug:3» у остальных проектов. */
  taskKey: string | null;
  /** Координатор доски agtx (/agtx:oneshot): не закрывается по простою. */
  coordinator: boolean;
  title: string;
  status: SessionStatus;
  permissionMode: PermissionModeName | null;
  model: string | null;
  cwd: string;
  costUsd: number;
  createdAt: string;
  mcp: { name: string; status: string }[];
  error: string | null;
  /** Идёт ход (Rust-сервер): начало, первое событие и текст, повтор api_retry, ошибка API. */
  turn?: TurnInfo;
  /** Модель, которая отказалась от картинок (по ошибке из CLIProxy). */
  imagesRejectedBy?: string;
  /** Модель, которой назвался ответ провайдера, если не совпала с выбранной (`anthropic/claude-…` у
   * `bothub/claude-…`): только для подсказки, маршрут и расход — по `model`. */
  reportedModel?: string;
  /** Модель, с которой запущен процесс CLI (по ней слоты окружения): смена через границу подписки —
   * перезапуском. */
  launchModel?: string;
  /** Разговор начат заново вместо этого (прежний слишком большой для провайдера). */
  rolledFrom?: string;
  /** У провайдера модели кончились деньги или квота: полоса «BotHub: баланс исчерпан…». */
  exhausted?: ProviderExhausted;
  /** Модель в ходе повторяет одно и то же (`desk-claude/src/loop_guard.rs`): полоса «похоже, она не
   * видит результаты инструментов». Снимается следующим ходом. */
  loopAlert?: LoopAlert;
  /** Контекст разговора по последнему ответу модели (токены). */
  contextTokens?: number;
  /** Сколько раз CLI сжал контекст в этом процессе. */
  compactions?: number;
}

/** Сработка защиты от петли: что повторяется, сколько раз, прерван ли ход. */
export interface LoopAlert {
  kind: 'tool' | 'text' | 'empty';
  count: number;
  /** Что повторяется, коротко: вызов или начало текста. */
  what: string;
  /** С какого повтора ход прерывается сам; 0 — не прерывается (`loopGuard.autoInterruptAt`). */
  autoInterruptAt: number;
  interrupted: boolean;
  at: string;
}

/** Текущий ход сессии: по нему панель видит зависший ответ. */
export interface TurnInfo {
  startedAt: string;
  firstEventAt?: string;
  firstTokenAt?: string;
  retry?: RetryInfo;
  error?: string;
  messages: number;
  /** Идёт сжатие контекста: показывается в полосе хода, не в ленте. */
  compacting?: boolean;
}

/** `system/api_retry` из stream-json Claude Code. */
export interface RetryInfo {
  attempt: number;
  maxRetries: number;
  error: string;
  status?: number;
  delayMs?: number;
  /** Сколько CLI ждал заголовков ответа. */
  waitedMs?: number;
  at: string;
}

/** `GET /api/claude/sessions/:id/upstream` — ошибки CLIProxy с начала хода. */
export interface UpstreamErrors {
  ok: boolean;
  error: string | null;
  since: number;
  errorLogs: { name: string; size: number; modified: number; excerpt: string }[];
  lines: string[];
  hint: string | null;
}

/** `GET /api/claude/sessions/:id/log` — хвост журнала сессии. */
export interface SessionLogTail {
  path: string | null;
  dir: string;
  serverLog: string;
  size: number;
  text: string;
}

/** Модель для сессии (`GET /api/claude/models`, только Rust-сервер). */
export interface ModelEntry {
  id: string;
  label: string | null;
  /** Семейство: claude, openai, gemini, qwen, grok, kimi, other (возможны и новые). */
  provider: string;
  ownedBy: string | null;
  /** Учётки CLIProxy, которые обслуживают модель. */
  accounts: string[];
  /** Хотя бы одна учётка рабочая. */
  available: boolean;
  /** proxy — от CLIProxy, config — из claude.models, alias — алиас Claude Code. */
  source: string;
  /** У провайдера кончились деньги или квота («BotHub: баланс исчерпан…», только Rust-сервер). */
  exhausted?: string;
}

/** Провайдер без денег или квоты (сессия: `SessionState.exhausted`). */
export interface ProviderExhausted {
  provider: string;
  label: string;
  kind: 'balance' | 'quota' | 'no_auth' | string;
  reason: string;
  detail: string;
  at: string;
}

export interface ModelsInfo {
  ok: boolean;
  error: string | null;
  /** Модель по умолчанию проекта (claude.model); null — из настроек Claude Code. */
  defaultModel: string | null;
  /** Последняя модель чатов проекта (Rust-сервер): выбор модели нового чата по умолчанию. */
  lastModel?: string | null;
  models: ModelEntry[];
}

/** Самые используемые модели проекта (`GET /api/models/usage?project=`, только Rust-сервер). */
export interface ModelUsageInfo {
  project: string;
  projectName: string;
  /** project — по истории проекта; all — у проекта истории нет, по всем проектам. */
  scope: 'project' | 'all';
  models: { model: string; turns: number; total: number; lastUsed: string }[];
}

export interface AskQuestion {
  question: string;
  header: string;
  multiSelect: boolean;
  options: { label: string; description: string }[];
}

/** Субагент у вызова Task/Agent. */
export interface SubagentInfo {
  model?: string;
  agentId?: string;
  /** Запущен в фоне: конец — по уведомлению CLI. */
  background?: boolean;
}

export type ChatItem =
  | {
      kind: 'user';
      id: string;
      ts: string;
      text: string;
      withContext: boolean;
      attachments?: ChatAttachment[];
      /** В очереди панели: идёт ход, модели ещё не отправлено. */
      queued?: boolean;
    }
  | { kind: 'assistant'; id: string; ts: string; text: string; streaming: boolean; parentId: string | null }
  | { kind: 'thinking'; id: string; ts: string; text: string }
  | {
      kind: 'tool';
      id: string;
      ts: string;
      name: string;
      input: unknown;
      status: 'running' | 'ok' | 'error' | 'denied';
      result: string | null;
      parentId: string | null;
      /** Когда пришёл результат (ISO); нет — ещё идёт, прерван или старая запись. */
      endTs?: string;
      /** Вызов субагента (Task/Agent): что известно о нём. Его элементы — с `parentId` этого вызова. */
      subagent?: SubagentInfo;
    }
  | {
      kind: 'permission';
      id: string;
      ts: string;
      toolName: string;
      toolUseId: string | null;
      input: unknown;
      title: string | null;
      description: string | null;
      reason: string | null;
      canRemember: boolean;
      /** Что запомнит «Разрешать всегда» панели: части команды Bash или имя инструмента. */
      rememberLabel: string[] | null;
      /** Опасное действие: не предлагать одобрение одной кнопкой по умолчанию. */
      defaultToNo: boolean;
      questions: AskQuestion[] | null;
      status: 'pending' | 'allowed' | 'denied' | 'cancelled';
      /** Просит субагент: описание его задачи. */
      subagent?: string;
    }
  | {
      kind: 'result';
      id: string;
      ts: string;
      costUsd: number;
      durationMs: number;
      turns: number;
      isError: boolean;
      text: string | null;
      /** После ошибки хода: `continue` — ход оборвался, разговор цел, можно «Продолжить». */
      recover?: 'continue' | null;
    }
  | { kind: 'notice'; id: string; ts: string; level: 'info' | 'error'; text: string };

export type SessionEvent =
  /** items — хвост ленты; older — сколько элементов раньше него не прислано (Rust-сервер, `GET …/items?before=`). */
  | { type: 'snapshot'; state: SessionState; items: ChatItem[]; older?: number }
  | { type: 'state'; state: SessionState }
  | { type: 'item'; item: ChatItem }
  | { type: 'delta'; id: string; text: string }
  /** Элемент убран из ленты (сообщение снято из очереди). */
  | { type: 'removed'; id: string }
  /** CLI что-то прислал (размышления, служебное): ход жив. */
  | { type: 'activity'; at: string; what: string };

/** `GET /api/claude/sessions/:id/items?before=<id>&limit=<n>` — старые элементы ленты. */
export interface ChatItemsPage {
  items: ChatItem[];
  older: number;
}

export interface StoredSession {
  sdkSessionId: string;
  projectId: string;
  taskKey: string | null;
  /** Рабочая папка: по ней Claude Code ищет транскрипт. */
  cwd?: string;
  coordinator?: boolean;
  title: string;
  createdAt: string;
  lastActiveAt: string;
}

/** Чат в менеджере чатов (`GET /api/claude/sessions/stored?project=`). */
export interface ChatInfo extends StoredSession {
  userMessages: number;
  turns: number;
  /** Владелец ничего не писал или меньше двух ходов. */
  empty: boolean;
  /** Байт в файлах Claude Code (транскрипт и соседи). */
  size: number;
  transcript: boolean;
  /** Открыт сейчас. */
  live: boolean;
  /** Почему удалить нельзя (куратор, задача доски в работе). */
  locked?: string;
  /** Старый чат проекта со своей доской: можно «Сделать куратором». */
  canAdopt?: boolean;
}

/** Ответ удаления чатов: что убрано, что пропущено, токен «Отменить». */
export interface ChatRemoval {
  removed: StoredSession[];
  skipped: { sdkSessionId: string; title: string; reason: string }[];
  files: boolean;
  undoToken: string | null;
  undoMs: number;
}

export interface SessionsForContext {
  active: SessionState[];
  stored: StoredSession[];
  /** Проект со своей доской (Rust-сервер): чат проекта — куратор, плюс по чату на задачу. */
  board?: BoardChats;
}

/** Чаты проекта со своей доской: один куратор и чаты задач. */
export interface BoardChats {
  curator: { sessionId: string | null; sdkSessionId: string | null; model: string | null; inbox: number };
  tasks: {
    id: string;
    number?: number;
    title: string;
    status: AgtxStatus;
    phaseStatus: string | null;
    sessionId: string | null;
    sdkSessionId: string | null;
    working: boolean;
  }[];
}

export type PermissionAnswer =
  | { behavior: 'allow'; remember?: boolean; answers?: Record<string, string>; mode?: PermissionModeName }
  | { behavior: 'deny'; message?: string };

/** События сборки (`ext::ExtEvent` на сервере): их типы дописывает `web/src/private/types.ts`. */
export interface ExtEvents {}

export type DeskEvent =
  | { type: 'tasks-changed'; source: 'vault' | 'git' | 'claude' | 'redmine' | 'board'; project?: string }
  | { type: 'sessions-changed' }
  | { type: 'board-changed'; project: string; connected: boolean }
  /** Новая сессия куратора своей доски (только Rust-сервер): чат куратора переходит на неё. */
  | { type: 'curator-session'; project: string; sessionId: string; previous?: string }
  /** Записан запрос к BotHub или ход модели Cursor (только Rust-сервер). */
  | { type: 'bothub-usage'; session?: string }
  | { type: 'cursor-usage'; session?: string }
  | { type: 'provider-health' }
  /** CLIProxy (пере)запущен или сменил провайдеров: сервер перечитал модели — обновить списки (только Rust-сервер). */
  | { type: 'models-changed' }
  /** Проект добавлен, изменён, удалён или переставлен: сервер собрал новый конфиг — списки проектов заново (только Rust-сервер). */
  | { type: 'projects-changed' }
  /** Сменился язык интерфейса (`ui.lang`): панель переводится без перезагрузки (только Rust-сервер). */
  | { type: 'lang-changed'; lang: 'ru' | 'en' }
  /** Изменилось состояние обновления S.L.V.S.; manual — проверка по запросу (только Rust-сервер). */
  | { type: 'update-changed'; manual: boolean }
  /** Место на диске (только Rust-сервер): чистка или смена «мало места»; low — свободно меньше порога. */
  | { type: 'disk-changed'; low: boolean }
  /** «Ждут решения» (только Rust-сервер): новый запрос и его решение или истечение. */
  | { type: 'approval-new'; approval: Approval }
  | { type: 'approval-resolved'; id: string; sessionId: string; state: ApprovalState; by: ApprovalBy | null; at: string | null }
  /** Остановка Claude на пороге лимита изменилась (только Rust-сервер); notice — уведомление. */
  | { type: 'claude-stop'; notice?: { title: string; body: string } }
  | { type: 'model-failover'; notice?: { title: string; body: string } }
  /** MCP или скиллы проекта изменились, или карточка ждёт владельца (только Rust-сервер). */
  | { type: 'mcp-changed'; project: string }
  /** Задача доски: агент взялся (working), закончил ход (idle), упал/встал (failed), в Done (только Rust-сервер). */
  | { type: 'board-pulse'; project: string; task: string; number: number; title: string; kind: 'working' | 'idle' | 'failed' | 'done' }
  | ExtEvents[keyof ExtEvents];

/** Файл или картинка, приложенные к сообщению Claude. url — отдача с ПК через /api/claude/uploads. */
export interface ChatAttachment {
  name: string;
  image: boolean;
  url: string;
  /** Что случилось с файлом по дороге: «уменьшена: 7,4 МБ → 1,2 МБ», «модель получит только путь». */
  note?: string;
}

// ---------- автоматическое переключение моделей (`/api/models/fallback`) ----------
