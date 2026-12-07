// Типы API: статус панели, источники, MCP Bothub, поиск в интернете, харнесс. Все импортируются через shared/types.ts.

import type { CommitInfo } from './redmine.ts';

export interface RepoInfo {
  name: string;
  path: string;
  remoteUrl: string | null;
  webUrl: string | null;
  base: string | null;
  currentBranch: string | null;
  dirty: number;
  /** Относительно upstream текущей ветки. */
  ahead: number;
  behind: number;
  hasUpstream: boolean;
  lastCommit: CommitInfo | null;
  lastFetch: string | null;
  meta: ProjectMeta | null;
  taskIds: number[];
  /** Задачи рабочего проекта с веткой в этом репозитории. */
  taskKeys?: string[];
  error?: string;
}

export interface ProjectMeta {
  relPath: string;
  obsidianUrl: string;
  kind: string | null;
  stack: string[];
  pm: string | null;
  dependsOn: string[];
  summary: string | null;
}

export interface SourceStatus {
  ok: boolean;
  message: string;
  /** Не подключено (не настроено): серым, без красного. */
  off?: boolean;
}

export interface AppStatus {
  redmine: SourceStatus & { user: string | null; url: string };
  obsidian: SourceStatus & { vault: string; path: string };
  git: SourceStatus & { root: string; repos: number };
  claude: SourceStatus & { executable: string; cwd: string; additionalDirectories: string[] };
  harness: HarnessStatus;
  /** Bothub настроен (проект `bothub`, ключ BOTHUB_API_KEY или модели BotHub в CLIProxy): без него панель о нём молчит. */
  bothub?: boolean;
  /** Версия сборки из тегов vX.Y.Z (`0.1.5`, между тегами — `0.1.5-3-gabc1234`). */
  version?: string;
}

/** MCP прода проекта (`GET /api/p/:pid/prod-mcp`, только Rust-сервер). */
export type ProdMcpKind = 'clickhouse' | 'postgres' | 'grafana' | 'other';

export type ProdMcpState = 'imported' | 'configured' | 'no_credentials' | 'not_installed' | 'unsupported';

export interface ProdMcpServer {
  name: string;
  kind: ProdMcpKind;
  /** imported — скопирован из настроек Cursor/Claude; envFile — запасной путь через `<проект>-prod-mcp.env`. */
  origin: 'imported' | 'envFile';
  source: string;
  flavor: string;
  /** Что добавлено для «только чтения» (без значений секретов). */
  added: string[];
  notes: string[];
  readTools: string[];
  /** Ещё лежит в общих mcpServers ~/.claude.json — виден всем проектам. */
  global: boolean;
  transport: 'stdio' | 'http' | 'sse' | string;
  /** Программа stdio-сервера (полный путь, если нашлась). */
  command: string | null;
}

/** Сервер общих настроек Cursor/Claude Desktop, не похожий на Bothub: можно импортировать. */
export interface ProdMcpOffered {
  name: string;
  source: string;
  transport: string;
}

/** `POST /api/p/:pid/prod-mcp/probe`: запуск каждого сервера с MCP initialize. */
export interface ProdMcpProbeResult {
  name: string;
  transport: string;
  ok: boolean;
  ms: number;
  server: string | null;
  tools: number | null;
  error: string | null;
  /** Хвост stderr упавшего сервера (секреты вырезаны). */
  stderr: string | null;
}

export interface ProdMcpProbe {
  results: ProdMcpProbeResult[];
  /** Что CLI сообщил при старте открытых сессий Bothub (`mcp_servers` из init). */
  cli: { session: string; name: string; status: string }[];
  status: ProdMcpStatus;
}

/** `POST /api/redmine/check`: откуда ключ (только название) и ответ Redmine. */
export interface RedmineCheck {
  ok: boolean;
  problem: 'no_key' | 'unauthorized' | 'timeout' | 'network' | 'http' | null;
  message: string;
  user: string | null;
  url: string;
  urlSource: string;
  keySource: string | null;
  keysFile: string | null;
}

export interface ProdMcpKindStatus {
  kind: ProdMcpKind;
  label: string;
  state: ProdMcpState;
  message: string;
  servers: ProdMcpServer[];
  missing: string[];
  install: string | null;
}

/** `GET /api/web/status`: MCP «web» — поиск в интернете для всех сессий (desk-server `web_mcp/`). */
export interface WebSearchStatus {
  enabled: boolean;
  /** `web.search.provider` из конфига. */
  configured: string;
  provider: 'duckduckgo' | 'brave' | 'tavily' | 'exa' | 'searxng' | null;
  label: string;
  /** Провайдер с ключом или свой SearXNG. */
  keyed: boolean;
  note: string | null;
  /** Какие ключи есть (только наличие). */
  keys: Record<'brave' | 'tavily' | 'exa' | 'searxng', boolean>;
  envFile: string;
  builtinDisabledForNonAnthropic: boolean;
  respectRobots: boolean;
  last: { provider: string | null; ok: boolean; at: string; error: string | null } | null;
}

export interface ProdMcpStatus {
  configFile: string | null;
  envFile: string;
  kinds: ProdMcpKindStatus[];
  global: string[];
  error: string | null;
  offered?: ProdMcpOffered[];
  /** Прочитанные файлы настроек. */
  sources?: string[];
  /** Сняли ли окружение входной оболочки (PATH, ключи из .zshrc). */
  loginShell?: string | null;
}

export interface HarnessStatus extends SourceStatus {
  /** Папка харнеса; null — не найден. */
  path: string | null;
  /** Claude из панели запускается в папке харнеса. */
  active: boolean;
  skills: string[];
  agents: string[];
  lessons: number;
}

export interface PlanDoc {
  relPath: string;
  obsidianUrl: string;
  updated: string | null;
  body: string;
}

// ---------- Claude ----------
