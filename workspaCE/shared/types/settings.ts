// Типы API: MCP и скиллы проекта, настройки проектов. Все импортируются через shared/types.ts.

export interface SecurityFinding {
  severity: string;
  rule: string;
  title: string;
  file: string | null;
  line: number | null;
  /** LLM-этап сканера счёл находку ложной. */
  disagreed: boolean;
}

/** Проверка безопасности: running | safe | caution | high | unchecked | error. */
export interface SecurityVerdict {
  status: 'running' | 'safe' | 'caution' | 'high' | 'unchecked' | 'error';
  recommendation: string | null;
  score: number | null;
  scanner: string | null;
  llm: boolean;
  findings: SecurityFinding[];
  report: string | null;
  note: string | null;
  at: string;
}

export interface ScannerStatus {
  installed: boolean;
  path: string | null;
  version: string | null;
  pinned: string;
  llmModel: string | null;
  install: string;
  uv: boolean;
}

export interface McpVar {
  name: string;
  value: string;
}

export interface ProjectMcpServer {
  name: string;
  transport: string;
  command: string | null;
  args: string[];
  url: string | null;
  env: McpVar[];
  headers: McpVar[];
  status: 'ok' | 'error' | 'unknown' | 'needs_env';
  missingEnv: string[];
  requiredEnv: string[];
  tools: number | null;
  toolNames: string[];
  probeError: string | null;
  probeStderr: string | null;
  probedAt: string | null;
  readonlyTools: string[];
  proposedReadonly: string[];
  added: string[];
  note: string | null;
  source: string | null;
  addedBy: string;
  shell: boolean;
  scan: SecurityVerdict | null;
  overrideReason: string | null;
  managed: string | null;
}

export interface ProjectMcpChange {
  id: string;
  op: 'add' | 'update' | 'remove';
  name: string;
  definition: Record<string, unknown> | null;
  readonlyTools: string[];
  note: string | null;
  requiredEnv: string[];
  missingEnv: string[];
  by: string;
  at: string;
  shell: boolean;
  warnings: string[];
  source: string | null;
  scan: SecurityVerdict | null;
}

export interface ProjectMcpList {
  project: string;
  servers: ProjectMcpServer[];
  pending: ProjectMcpChange[];
  changedAt: string | null;
  autoApprove: boolean;
  configFile: string;
  keysFile: string;
}

export interface SkillChange {
  id: string;
  op: 'add' | 'update' | 'remove';
  name: string;
  repo: string;
  source: { kind: string; url: string | null; path: string | null; ref: string | null; commit: string | null };
  description: string;
  license: string | null;
  licenseFile: string | null;
  files: string[];
  note: string | null;
  by: string;
  at: string;
  warnings: string[];
  scan: SecurityVerdict | null;
}

export interface SkillList {
  skills: { name: string; description: string; repo: string }[];
  pending: SkillChange[];
  git: 'merge' | 'ask';
}

/** Запись проекта на странице настроек (`/api/settings/projects`). Ключи — только «задан/не задан». */
export interface ProjectRepoSetting {
  name?: string;
  path: string;
  host?: 'github' | 'gitlab';
  url?: string;
}

export interface ProjectSettings {
  id: string;
  name: string;
  reposRoot?: string | null;
  repos?: (string | ProjectRepoSetting)[];
  defaultRepo?: string | null;
  github?: string | null;
  agtx?: boolean | string | { path?: string; autostart?: boolean } | null;
  bugsFile?: string | null;
  notesDir?: string | null;
  git?: 'ask' | 'merge';
  /** `project` — в папках проекта без карточек; `all` — всё, кроме опасного; `ask` — спрашивать. */
  autonomy?: 'project' | 'all' | 'ask';
  autoComplete?: boolean | null;
  claude?: { cwd?: string | null; additionalDirectories?: string[] | null; model?: string | null };
  redmine?: boolean | { enabled?: boolean; url?: string | null; envFallback?: boolean };
  prodMcp?: boolean;
  vault?: { tasksDir?: string; projectsDir?: string; planFile?: string } | null;
  redmineBoard?: { agtx?: unknown } | null;
  taskSources?: { github?: boolean; gitlab?: boolean } | null;
  /** Стиль общения с владельцем (`board/style.rs`); пусто — общий стиль или как раньше. */
  communicationStyle?: { curator?: string; agents?: string } | null;
  secrets: { redmineApiKey: boolean; gitlabToken: boolean };
  running: boolean;
  /** Без своих `repos`: git-репозитории, найденные в папке `reposRoot` (только для показа, не сохраняется). */
  foundRepos?: { name: string; path: string }[];
  [key: string]: unknown;
}

export interface SettingsInfo {
  projects: ProjectSettings[];
  restartNeeded: boolean;
  storeFile: string;
  migratedAt: string | null;
  redmineProject: string | null;
  boardProject: string | null;
  app: Record<string, unknown>;
  /** «Добавить S.L.V.S. как проект» (`board/selfproj.rs`): поставлен ли из клона и добавлен ли уже. */
  selfProject?: { installed: boolean; repo: string | null; branch: string | null; added: boolean };
  /** Общий стиль общения для всех проектов (`board/style.rs`, `POST /api/settings/style`). */
  communicationStyle?: { curator?: string; agents?: string } | null;
}

// ---------- ворота качества перед слиянием (`board/quality/`) ----------
