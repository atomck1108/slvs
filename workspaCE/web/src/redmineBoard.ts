// Задачи Redmine на доске проекта с Redmine — чистые функции (тест: redmineBoard.test.ts).
// Карточки берутся из того же списка, что страница задач (`/api/tasks` → TaskSummary), и встают
// в колонки доски по этапу Redmine; агент сам не запускается — «Взять агентом» заводит задачу доски.
import type { AgtxStatus, Stage, TaskSummary } from '../../shared/types.ts';

/**
 * Колонка доски для этапа Redmine (этап считает сервер по статусу: `redmine.rs::stage_of_status`).
 * Закрытые (`done`) на доску не попадают: у них уже нет работы для агента.
 */
export function redmineColumn(stage: Stage): AgtxStatus | null {
  switch (stage) {
    case 'new':
      return 'backlog';
    case 'dev':
      return 'running';
    case 'review':
    case 'test':
      return 'review';
    case 'deploy':
      return 'done';
    default:
      return null;
  }
}

/** Репозитории задачи: проекты (из заметки, веток, угаданные) и ветки — без повторов. */
export function redmineRepos(t: TaskSummary): string[] {
  const out: string[] = [];
  for (const r of [...t.projects.filter((p) => p.known).map((p) => p.name), ...t.branches.map((b) => b.repo)]) {
    if (!out.includes(r)) out.push(r);
  }
  return out;
}

/** Поиск, как у карточек доски: «12» / «#12» — номер, иначе подстрока заголовка. */
export function matchesRedmine(t: TaskSummary, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const num = /^#?(\d+)$/.exec(q)?.[1];
  if (num) return String(t.id) === num;
  return `#${t.id} ${t.title}`.toLowerCase().includes(q);
}

export interface RedmineBoard {
  /** Карточки по колонкам (после фильтра репозитория и поиска). */
  byStatus: Partial<Record<AgtxStatus, TaskSummary[]>>;
  /** Сколько на доске всего (без фильтров) и по репозиториям — для шапки и полосы репозиториев. */
  total: number;
  byRepo: Record<string, number>;
}

/**
 * Раскладка задач Redmine: без закрытых и без тех, у кого уже есть своя задача доски (`linked` —
 * номера Redmine задач доски: показывается только она). `repo` — фильтр полосы: задача без
 * репозитория видна только под «Все репозитории».
 */
export function redmineBoard(tasks: TaskSummary[], linked: Set<number>, repo: string | null, query: string): RedmineBoard {
  const out: RedmineBoard = { byStatus: {}, total: 0, byRepo: {} };
  for (const t of tasks) {
    const col = redmineColumn(t.stage);
    if (!col || linked.has(t.id)) continue;
    const repos = redmineRepos(t);
    out.total++;
    for (const r of repos) out.byRepo[r] = (out.byRepo[r] ?? 0) + 1;
    if (repo && !repos.includes(repo)) continue;
    if (!matchesRedmine(t, query)) continue;
    (out.byStatus[col] ??= []).push(t);
  }
  return out;
}

/** Сколько карточек Redmine в колонках — для счётчиков колонок и «скрытые: Review (N)». */
export function redmineCounts(b: RedmineBoard): Partial<Record<AgtxStatus, number>> {
  const out: Partial<Record<AgtxStatus, number>> = {};
  for (const [k, v] of Object.entries(b.byStatus)) out[k as AgtxStatus] = v.length;
  return out;
}
