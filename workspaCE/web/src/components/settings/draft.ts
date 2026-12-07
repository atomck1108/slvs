import type { ProjectRepoSetting, ProjectSettings } from '../../../../shared/types.ts';

export type RepoRow = { name: string; path: string; host: '' | 'github' | 'gitlab'; url: string };

export interface Draft {
  name: string;
  cwd: string;
  extraDirs: string;
  model: string;
  reposRoot: string;
  git: 'ask' | 'merge';
  autonomy: 'ask' | 'project' | 'all';
  autoComplete: '' | 'on' | 'off';
  repos: RepoRow[];
  defaultRepo: string;
  github: string;
  githubIssues: boolean;
  bugsFile: string;
  notesDir: string;
  redmine: boolean;
  redmineUrl: string;
  vaultTasks: string;
  vaultProjects: string;
  vaultPlan: string;
  hints: string;
  prodMcp: boolean;
}

export const str = (v: unknown): string => (typeof v === 'string' ? v : '');

function repoRows(p: ProjectSettings): RepoRow[] {
  return (p.repos ?? []).map((r) =>
    typeof r === 'string' ? { name: '', path: r, host: '', url: '' } : { name: r.name ?? '', path: r.path, host: r.host ?? '', url: r.url ?? '' },
  );
}

export function toDraft(p: ProjectSettings): Draft {
  const red = typeof p.redmine === 'object' && p.redmine ? p.redmine : { enabled: p.redmine === true };
  return {
    name: p.name,
    cwd: str(p.claude?.cwd),
    extraDirs: (p.claude?.additionalDirectories ?? []).join('\n'),
    model: str(p.claude?.model),
    reposRoot: str(p.reposRoot),
    git: p.git === 'merge' ? 'merge' : p.git === 'ask' ? 'ask' : 'merge',
    autonomy: p.autonomy === 'project' || p.autonomy === 'all' ? p.autonomy : 'ask',
    autoComplete: p.autoComplete === true ? 'on' : p.autoComplete === false ? 'off' : '',
    repos: repoRows(p),
    defaultRepo: str(p.defaultRepo),
    github: str(p.github),
    githubIssues: p.taskSources?.github !== false,
    bugsFile: str(p.bugsFile),
    notesDir: str(p.notesDir),
    redmine: red.enabled !== false && Boolean(p.redmine),
    redmineUrl: str(red.url),
    vaultTasks: str(p.vault?.tasksDir),
    vaultProjects: str(p.vault?.projectsDir),
    vaultPlan: str(p.vault?.planFile),
    hints: p.hints ? JSON.stringify(p.hints, null, 2) : '',
    prodMcp: p.prodMcp === true,
  };
}

export const AUTONOMY_HINT: Record<Draft['autonomy'], string> = {
  ask: 'каждое действие вне правил «Разрешать всегда» — карточкой',
  project: 'правки, сборка, тесты и git в папках проекта без карточек; сомнительное и опасное спрашивает',
  all: 'без карточек всё, кроме опасного (sudo, диск, переписывание истории git, удаление вне проекта, curl | sh, ключи); вопросы и план — карточкой',
};

export const orNull = (s: string) => (s.trim() ? s.trim() : null);
const lines = (s: string) =>
  s
    .split('\n')
    .map((x) => x.trim())
    .filter(Boolean);

/** Черновик → запись проекта. Ключи, которых страница не знает, сервер оставляет как были. */
export function fromDraft(d: Draft, orig: ProjectSettings): Record<string, unknown> {
  // Перенесённый проект: пустой ключ один раз ищется в старых местах и переносится в настройки.
  const red = typeof orig.redmine === 'object' && orig.redmine ? orig.redmine : orig.redmine === true ? { envFallback: true } : {};
  const repos: (string | ProjectRepoSetting)[] = d.repos
    .filter((r) => r.path.trim())
    .map((r) => {
      const o: ProjectRepoSetting = { path: r.path.trim() };
      if (r.name.trim()) o.name = r.name.trim();
      if (r.host) o.host = r.host;
      if (r.url.trim()) o.url = r.url.trim();
      return o;
    });
  // Не тронутое на странице остаётся как было в записи (в том числе «нет ключа» со значением по умолчанию).
  const o = toDraft(orig);
  const hints: unknown = d.hints === o.hints ? (orig.hints ?? null) : d.hints.trim() ? JSON.parse(d.hints) : null;
  return {
    name: d.name.trim(),
    reposRoot: orNull(d.reposRoot),
    claude: { ...(orig.claude ?? {}), cwd: orNull(d.cwd), additionalDirectories: d.extraDirs.trim() ? lines(d.extraDirs) : null, model: orNull(d.model) },
    git: d.git,
    autonomy: d.autonomy,
    autoComplete: d.autoComplete === '' ? null : d.autoComplete === 'on',
    repos,
    defaultRepo: orNull(d.defaultRepo),
    github: orNull(d.github),
    taskSources: { ...(orig.taskSources ?? {}), github: d.githubIssues },
    bugsFile: orNull(d.bugsFile),
    notesDir: orNull(d.notesDir),
    redmine: d.redmine || orig.redmine ? { ...red, enabled: d.redmine, url: orNull(d.redmineUrl) } : null,
    vault: d.vaultTasks || d.vaultProjects || d.vaultPlan ? { tasksDir: orNull(d.vaultTasks) ?? undefined, projectsDir: orNull(d.vaultProjects) ?? undefined, planFile: orNull(d.vaultPlan) ?? undefined } : null,
    hints,
    prodMcp: d.prodMcp,
  };
}
