// Типы API: проекты, задачи agtx, своя доска, планирование, граф кода. Все импортируются через shared/types.ts.

import type { BranchState, CommitInfo, Readiness, Stage, TaskNote } from './redmine.ts';
import type { QualityRun } from './quality.ts';

export interface ProjectInfo {
  id: string;
  name: string;
  /** redmine — проект с задачами Redmine; work — проект с GitHub, доской, реестром багов и заметками. */
  kind: 'redmine' | 'work';
  claudeCwd: string;
  features: {
    redmine: boolean;
    github: string | null;
    /** Вкладка доски (у проекта с Redmine — и без репозиториев: там причина, почему доски нет). */
    board: boolean;
    bugs: string | null;
    notes: string | null;
    repos: number;
  };
}

export interface ProjectStatus {
  id: string;
  sources: { key: string; label: string; ok: boolean; message: string; off?: boolean }[];
}

export interface GithubIssue {
  number: number;
  title: string;
  state: 'OPEN' | 'CLOSED';
  url: string;
  labels: string[];
  updatedAt: string;
  body: string;
}

export interface GithubPr {
  number: number;
  title: string;
  state: 'OPEN' | 'CLOSED' | 'MERGED';
  url: string;
  branch: string;
  isDraft: boolean;
  reviewDecision: string | null;
  updatedAt: string;
  mergedAt: string | null;
  /** Номера issue из «Closes #N» и т. п. */
  closes: number[];
  body: string;
}

export type AgtxStatus = 'backlog' | 'planning' | 'running' | 'review' | 'done';

export type AgtxPhaseStatus = 'working' | 'ready' | 'blocked' | 'idle' | 'exited' | 'queued' | 'failed';

export interface AgtxTask {
  id: string;
  title: string;
  description: string | null;
  status: AgtxStatus;
  agent: string | null;
  phaseStatus: AgtxPhaseStatus | null;
  phaseAgeSecs: number | null;
  agentState: string | null;
  blockedReason: string | null;
  branch: string | null;
  prNumber: number | null;
  prUrl: string | null;
  worktreePath: string | null;
  depsSatisfied: boolean;
  referencedTasks: string[];
  escalation: string | null;
  updatedAt: string | null;
  /** Модель следующего запуска агента (только Rust-сервер); null — Claude Code по умолчанию. */
  model?: string | null;
  /** Откуда модель: своя у задачи, доски, решение маршрутизатора, запасная на время остановки Claude. */
  modelSource?: 'task' | 'project' | 'router' | 'fallback' | null;
  /** Своя модель задачи: `auto`, `default` или id. */
  modelOverride?: string | null;
  /** Что выбрано с учётом доски: `auto`, `default`, id. */
  modelChoice?: string | null;
  /** Решение маршрутизатора (Grok). */
  route?: RouterDecision | null;
  /** С какой моделью агент запущен последний раз ('' — по умолчанию); нет — ещё не запускался. */
  launchedModel?: string | null;
  /** Агент переключён на запасную модель (`failover.rs`): причина. */
  failoverReason?: string | null;
  /** Свой уровень рассуждения задачи (`low`…`max`); нет — уровень доски. */
  effort?: string | null;
  /** Как уровень лёг на модель при последнем запуске: «--effort=high», «вариант модели …», «не применяется к …». */
  effortNote?: string | null;
  /** Пауза: своя модель недоступна, а модели не слабее нет — причина. */
  failoverPause?: string | null;
  /** Своя доска: живая сессия агента (id панели). */
  sessionId?: string | null;
  /** Своя доска: у задачи была сессия (её можно открыть или продолжить). */
  hasSession?: boolean;
  /** Своя доска: репозиторий задачи (у проектов с несколькими). */
  repo?: string | null;
  redmine?: number | null;
  /** Фаза, которая ждёт места или зависимостей. */
  pendingPhase?: string | null;
  /** Итог последнего хода агента. */
  lastReport?: string | null;
  /** Своя доска: план агента одной строкой «2/5 · текущий пункт» (`memory::card_line`). */
  planLine?: string | null;
  /** Своя доска: критерии готовности («готово, когда…», `quality/`). */
  acceptance?: string;
  /** Сколько раз подряд ревью или проверки вернули задачу в работу. */
  returns?: number;
  /** Модель, на которую задачу перезапустили после возвратов. */
  retryModel?: string | null;
  /** Последний прогон ворот качества перед слиянием. */
  quality?: QualityRun | null;
  /** Кто завёл: owner, curator, redmine, agtx. */
  source?: string;
  /** Пришла из agtx и ещё ведётся там: только чтение. */
  readonly?: boolean;
  /** Собеседники агента: id → read | message. */
  peers?: Record<string, string>;
  /** Своя доска: важность (очередь запускает сначала срочные). */
  priority?: TaskPriority;
  /** Ручной порядок внутри уровня важности. */
  order?: number;
  /** Заморожена: очередь её не запускает. */
  frozen?: boolean;
  /** Делает куратор сам (`take_task`): заморожена, агента нет. */
  curator?: boolean;
  /** Почему задача стоит и сама не пойдёт (карточка — внизу колонки, приглушена); null — живая. */
  dormant?: string | null;
  /** Своя доска: видимый номер задачи в проекте (#12). */
  number?: number;
  /** Своя доска: номер задачи в agtx, если пришла оттуда (вторичная отметка). */
  agtxRef?: string | null;
  /** Своя доска: разговор агента (для «Продолжить»). */
  sdkSessionId?: string | null;
  /** Бюджет задачи, $ (`budget.rs`), и сколько потрачено по текущим ценам. */
  budget?: number | null;
  spent?: number;
  /** Задача на паузе по бюджету: ждёт решения владельца. */
  budgetPaused?: boolean;
  /** Размер S/M/L. */
  size?: string | null;
  /** Своя доска, очередь (`schedule.rs`): оценка размера панелью, пока размера нет. */
  sizeEst?: string | null;
  /** Файлы задачи из плана. */
  touches?: string[];
  /** Planning пропущен по размеру. */
  skippedPlanning?: boolean;
  /** Планирует заранее в доп. слоте. */
  prePlan?: boolean;
  /** Почему ждёт в очереди: «ждёт #N: пересекаются файлы …», «план готов, ждёт слота». */
  waitReason?: string | null;
}

/** Планирование задачи для её страницы (`GET …/tasks/:id/schedule`). */
export interface TaskSchedule {
  id: string;
  size: string | null;
  sizeEst: string | null;
  touches: string[];
  touched: string[];
  skippedPlanning: boolean;
  prePlan: boolean;
  waitReason: string | null;
}

export interface ScheduleSizeRow {
  size: string;
  skippedPlanning: boolean;
  tasks: number;
  done: number;
  finished: number;
  successRate: number | null;
  avgReturns: number;
  avgCost: number | null;
  avgMinutes: number | null;
}

/** Очередь проекта (`GET /api/p/:pid/board/schedule`). */
export interface ScheduleInfo {
  avoidOverlap: boolean;
  overlapStrictness: 'file' | 'dir';
  maxWaitMinutes: number;
  skipPlanningFor: string[];
  skipExplicit: boolean;
  skipActive: string[];
  gateHasChecks: boolean;
  prePlanSlots: number;
  maxParallel: number;
  /** Свой потолок проекта (`scheduling.maxParallel`); null — общий. */
  maxParallelOwn?: number | null;
  /** Общий потолок панели (`board.maxParallel`). */
  maxParallelDefault?: number;
  sizes: ScheduleSizeRow[];
  waiting: { id: string; number: number; title: string; wait: string }[];
}

/** Граф кода проекта (`GET /api/p/:pid/code-graph`, `board/code_graph_desk.rs`). */
export interface CodeGraphStats {
  builtAt: string;
  files: number;
  symbols: number;
  sourceBytes: number;
  indexBytes: number;
  ms: number;
  reparsed: number;
  error?: string;
}

export interface CodeGraphInfo {
  enabled: boolean;
  models: 'all' | 'nonClaude';
  engine: string;
  languages: string[];
  tools: string[];
  toolTokens: number;
  overhead: { model: string; uncached: number; cached: number; claude: boolean }[];
  repos: { name: string; path: string; stats: CodeGraphStats | null }[];
}

export type TaskPriority = 'urgent' | 'high' | 'normal' | 'low';

/** Колонки своей доски (одни на ПК и телефоне, хранятся в файле доски). */
export interface BoardColumnSettings {
  /** Скрытые вручную: backlog, planning, running, review, done, active («В работе»). */
  hiddenColumns: string[];
  /** Прятать пустые Planning и Review. */
  autoHideEmpty: boolean;
  /** Этапы как отметки: Planning, Running, Review — одна колонка «В работе». */
  mergePhases: boolean;
  /** Компактные карточки (по умолчанию) или подробные. */
  compact?: boolean;
}

/** Решение маршрутизатора моделей. */
export interface RouterDecision {
  /** null — не выбрал, модель по умолчанию. */
  model: string | null;
  reason: string;
  refusalRiskClaude: 'low' | 'medium' | 'high' | null;
  alternatives: string[];
  /** Модель-маршрутизатор. */
  router: string | null;
  /** Запасное решение: маршрутизатора нет, он не ответил или ответил не по делу. */
  fallback: boolean;
  error: string | null;
  revision: string;
  claudeStopped: boolean;
  at: string;
  /** Повтор при запуске сменил модель. */
  changed?: boolean;
}

/** Модели агентов доски (только Rust-сервер). */
export interface BoardModels {
  /** `auto`, `default`, id; null — по умолчанию («Авто», если маршрутизатор включён). */
  defaultModel: string | null;
  fallbackModel: string | null;
  /** limits.claude.agtxFallbackModel. */
  globalFallbackModel: string | null;
  claudeStopped: boolean;
  effectiveDefault: string | null;
  routerOn: boolean;
  /** Уровень рассуждения доски (`board.effort`) — у задач без своего. */
  effort?: string | null;
}

export interface BoardState {
  /** agtx знает проект (его хоть раз открывали в agtx). */
  registered: boolean;
  /** TUI agtx запущен и выполняет переходы. */
  connected: boolean;
  /** TUI поднят панелью в tmux (его можно остановить отсюда). */
  owned: boolean;
  /** Команда, чтобы открыть TUI панели в терминале. */
  attachCommand: string | null;
  autoTrust: boolean | null;
  tasks: AgtxTask[];
  error: string | null;
  /** Модели агентов доски (только Rust-сервер). */
  models?: BoardModels | null;
  /** `native` — своя доска S.L.V.S. (без agtx, TUI и tmux). */
  engine?: 'native' | 'agtx';
  /** Политика git проекта: merge — панель вливает сама, ask — только дифф. */
  gitPolicy?: 'merge' | 'ask';
  maxParallel?: number;
  /** Слотов предпланирования сверх maxParallel (`schedule.rs`). */
  prePlanSlots?: number;
  /** Куратор проекта: живая сессия и непрочитанные заметки. */
  curator?: { sessionId: string | null; sdkSessionId: string | null; inbox: number } | null;
  /** Инструкции проекта для куратора и агентов. */
  instructions?: string;
  /** Своя доска: настройки колонок. */
  settings?: BoardColumnSettings;
}

export interface BugEntry {
  number: number;
  date: string;
  title: string;
  where: string;
  foundBy: string;
  status: string;
  commit: string;
}

export type WorkSource = 'agtx' | 'board' | 'pr' | 'issue' | 'bug' | 'note';

export interface WorkTask {
  key: string;
  projectId: string;
  source: WorkSource;
  title: string;
  stage: Stage;
  /** Подпись статуса: фаза agtx, статус бага, состояние PR. */
  statusLabel: string;
  updated: string | null;
  url: string | null;
  issue: GithubIssue | null;
  pr: GithubPr | null;
  agtx: AgtxTask | null;
  bug: BugEntry | null;
  note: TaskNote | null;
  branches: BranchState[];
  readiness: Readiness;
  sessions: number;
  /** Задача своей доски: всё — из доски и той же функции прогресса, что у карточки. */
  board?: BoardMark;
}

/** Задача своей доски на странице задач и в подробностях (`types.rs::BoardMark`). */
export interface BoardMark {
  id: string;
  number: number;
  status: string;
  phase: string | null;
  frozen: boolean;
  curator?: boolean;
  priority: string;
  percent: number;
  approximate: boolean;
  /** todos | plan | phase | git */
  progressSource: string;
  /** Номер задачи в agtx, если пришла оттуда (вторичная отметка). */
  agtxId?: string | null;
  dormant: string | null;
  pendingPhase: string | null;
  blockedReason: string | null;
  description: string;
  repo: string | null;
  branch: string | null;
  baseBranch: string | null;
  worktree: string | null;
  /** Живая сессия агента; `hasSession` — есть разговор, «Чат» его продолжит. */
  sessionId: string | null;
  hasSession: boolean;
  lastReport: string | null;
  prNumber: number | null;
  gitPolicy: 'merge' | 'ask' | string;
  auto: boolean;
  /** Автопуть словами: «идёт сама», «ждёт проверки — вольётся сама»… */
  autoFlow: string | null;
  /** Задача Redmine. */
  redmine?: number | null;
}

export interface BoardHistoryEntry {
  at: string;
  kind: string;
  text: string;
}

export interface WorkTaskDetail extends WorkTask {
  noteBody: string | null;
  commits: Record<string, CommitInfo[]>;
  dirtyFiles: Record<string, string[]>;
  /** История задачи своей доски. */
  history?: BoardHistoryEntry[];
}

// ---------- удалённый доступ (телефон) ----------
