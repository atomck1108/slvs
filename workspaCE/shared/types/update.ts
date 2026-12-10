// Типы API: обновление S.L.V.S. из клона или готовой сборки из релиза. Все импортируются через shared/types.ts.

export interface UpdateStatus {
  /** Обновление из программы есть: клон с install.json или готовая сборка из релиза. */
  configured: boolean;
  available: boolean;
  current: string;
  latest: string;
  branch: string;
  repo: string;
  /** Новые коммиты (до 20), новые сверху. */
  commits: { sha: string; subject: string }[];
  count: number;
  /** HEAD клона. */
  head: string;
  /** Локальные коммиты клона (слияния доски), которых нет ни в установленной сборке, ни в origin. */
  localCommits: { sha: string; subject: string }[];
  localCount: number;
  dirty: boolean;
  /** Свои коммиты и новое в origin: «Обновить» заведёт задачу обновления (слияние в её worktree). */
  diverged: boolean;
  behindLocal: number;
  headBranch: string | null;
  error?: string;
  checkedAt: string | null;
  /** У клона нет remote origin (установка из архива): fetch и сравнение с origin пропускаются,
   *  «Обновить» ставит локальные коммиты клона. Не ошибка; свой репозиторий подключается в настройках. */
  noOrigin: boolean;
  /** Адрес origin клона (пусто — не подключён). */
  originUrl: string;
  /** Как поставлено приложение: source — клон с install.json; готовая сборка — nsis | scoop | dmg | brew | arch. */
  kind?: string;
  /** Заметки релиза (готовая сборка). */
  notes?: string;
  /** Страница релиза (готовая сборка). */
  releaseUrl?: string;
  /** Готовую сборку обновляет менеджер пакетов или root: команда вместо кнопки «Обновить». */
  command?: string;
  /** Файл релиза для этой платформы. */
  asset?: string;
  /** Проект панели с клоном установки: в нём веб предлагает подключить свой репозиторий. */
  installProject?: string;
  checking: boolean;
  canApply: boolean;
  /** Почему «Обновить» не сработает. */
  blocked?: string;
  state: 'idle' | 'pulling' | 'building' | 'restarting' | 'failed';
  stage: { key: string; index: number; total: number; label: string } | null;
  /** 0–1, не убывает. */
  progress: number;
  elapsedSec: number | null;
  etaSec: number | null;
  logTail: string[];
  logPath: string | null;
  runStarted: number | null;
  runError?: string;
  /** Недавнее успешное обновление (`rollback` — это был откат). */
  updated: { from: string; to: string; at: number; rollback?: boolean } | null;
  /** Задача обновления поверх своих правок. */
  updateTask?: UpdateTaskView;
  /** Прежняя сборка для отката (null — нечем откатываться). */
  rollback: { commit: string; time: string } | null;
  /** Ответ `POST /api/update/apply`: пошла сборка или заведена задача обновления. */
  started?: { kind: 'build' } | { kind: 'task'; project: string; id: string; number: number };
}

export interface UpdateTaskView {
  project: string;
  id: string;
  number: number;
  title: string;
  /** origin/<ветка>, который вливается. */
  target: string;
  state: 'running' | 'blocked' | 'merged' | 'cancelled';
  reason?: string;
}

// ---------- проекты ----------
