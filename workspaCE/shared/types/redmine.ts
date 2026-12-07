// Типы API: задачи Redmine, заметки задач, ветки. Все импортируются через shared/types.ts.

/** Этап задачи по статусу Redmine. */
export type Stage = 'new' | 'dev' | 'review' | 'test' | 'deploy' | 'done';

export type StepState = 'done' | 'partial' | 'todo' | 'skip';

export interface ReadinessStep {
  key: string;
  label: string;
  state: StepState;
  /** Откуда взят вывод: «client: 3 коммита, не запушено». */
  detail: string;
}

export interface Readiness {
  steps: ReadinessStep[];
  /** 0–100 */
  percent: number;
  /** Что сделать дальше, одной строкой. */
  next: string | null;
  /** ⚠️ из заметки, незакоммиченные правки и т. п. */
  warnings: string[];
}

export interface RedmineIssue {
  id: number;
  url: string;
  subject: string;
  tracker: string;
  status: { id: number; name: string; isClosed: boolean };
  stage: Stage;
  priority: string;
  project: string;
  author: string;
  assignedTo: string | null;
  vectors: string[];
  createdOn: string;
  updatedOn: string;
}

export interface Journal {
  id: number;
  user: string;
  createdOn: string;
  notes: string;
  changes: string[];
}

export interface Attachment {
  id: number;
  filename: string;
  size: number;
  contentType: string;
  author: string;
  createdOn: string;
}

export interface RedmineIssueDetail extends RedmineIssue {
  description: string;
  journals: Journal[];
  attachments: Attachment[];
}

export interface TaskNote {
  /** Путь относительно волта, с прямыми слэшами. */
  relPath: string;
  absPath: string;
  title: string;
  taskId: number | null;
  /** Связи заметки рабочего проекта (frontmatter): issue, задача agtx, номер бага. */
  issue: number | null;
  agtxId: string | null;
  /** Задача своей доски (`board: <id>`). */
  boardId?: string | null;
  bug: number | null;
  kind: string | null;
  status: string | null;
  projects: string[];
  branches: string[];
  updated: string | null;
  obsidianUrl: string;
  mrLinks: string[];
  openQuestions: string[];
  warnings: string[];
  hasAnalysis: boolean;
}

export interface TaskNoteDetail extends TaskNote {
  body: string;
}

export interface BranchState {
  repo: string;
  branch: string;
  base: string;
  isCurrent: boolean;
  /** Коммитов относительно base. */
  ahead: number;
  behind: number;
  /** Незакоммиченных файлов, если ветка сейчас открыта. */
  dirty: number;
  /** Есть ли origin/<branch>. */
  onRemote: boolean;
  /** Коммитов, которых нет на origin/<branch>; null, если ветки на origin нет. */
  unpushed: number | null;
  merged: boolean;
  lastCommit: CommitInfo | null;
}

export interface CommitInfo {
  hash: string;
  subject: string;
  date: string;
}

export type ProjectSource = 'note' | 'branch' | 'guess';

export interface TaskProject {
  name: string;
  source: ProjectSource;
  known: boolean;
}

export interface TaskSummary {
  id: number;
  title: string;
  stage: Stage;
  redmine: RedmineIssue | null;
  note: TaskNote | null;
  projects: TaskProject[];
  branches: BranchState[];
  readiness: Readiness;
  sessions: number;
  /** Когда агент (чат Claude по задаче) последний раз что-то делал, ISO; нет чатов — нет поля. */
  lastAgentAt?: string;
}

export interface TaskDetail extends TaskSummary {
  redmineDetail: RedmineIssueDetail | null;
  noteBody: string | null;
  commits: Record<string, CommitInfo[]>;
  dirtyFiles: Record<string, string[]>;
}
