import { useEffect, useState } from 'react';

// Все проекты — на #/p/<id>/…; у проекта с Redmine ещё страницы задач Redmine (…/tasks, …/projects,
// …/plan). Прежние адреса без проекта (#/tasks/…, #/projects, #/plan, #/) — алиас HOME: App
// заменяет его на проект с Redmine (если такого нет — на первый проект).
export type Route =
  | { project: string; page: 'tasks'; taskId: number | null }
  | { project: string; page: 'projects'; focus: string | null }
  | { project: string; page: 'plan' }
  | { project: string; page: 'work'; key: string | null }
  | { project: string; page: 'board'; agent: string | null }
  | { project: string; page: 'repos' }
  | { project: string; page: 'remote' }
  | { project: string; page: 'limits' }
  | { project: string; page: 'settings'; section?: string };

/** Проект «пока не выбран»: адрес без проекта. Подчёркивание — не настоящий id (в память не пишется). */
export const HOME = '_home';

export function parseHash(hash: string): Route {
  const parts = hash.replace(/^#\/?/, '').split('?')[0].split('/').filter(Boolean);
  if (parts[0] === 'remote') return { project: lastProject(), page: 'remote' };
  if (parts[0] === 'limits') return { project: lastProject(), page: 'limits' };
  if (parts[0] === 'p' && parts[1] && parts[2] === 'settings') {
    // Служебный раздел настроек (_chats, _disk, _look…) — не проект: шапка остаётся на текущем проекте.
    if (parts[1].startsWith('_') && parts[1] !== HOME) return { project: lastProject(), page: 'settings', section: parts[1] };
    return { project: parts[1], page: 'settings' };
  }
  if (parts[0] === 'settings') return { project: lastProject(), page: 'settings' };
  const redminePage = (project: string, rest: string[]): Route | null => {
    if (rest[0] === 'tasks') {
      const id = Number(rest[1]);
      return { project, page: 'tasks', taskId: Number.isInteger(id) && id > 0 ? id : null };
    }
    if (rest[0] === 'projects') return { project, page: 'projects', focus: rest[1] ? decodeURIComponent(rest[1]) : null };
    if (rest[0] === 'plan') return { project, page: 'plan' };
    return null;
  };
  if (parts[0] === 'p' && parts[1]) {
    const project = parts[1];
    const redmine = redminePage(project, parts.slice(2));
    if (redmine) return redmine;
    if (parts[2] === 'board') return { project, page: 'board', agent: parts[3] ?? null };
    if (parts[2] === 'repos') return { project, page: 'repos' };
    return { project, page: 'work', key: parts[2] === 't' && parts[3] ? decodeURIComponent(parts[3]) : null };
  }
  return redminePage(HOME, parts) ?? { project: HOME, page: 'tasks', taskId: null };
}

/** Проект, открытый последним: страница «Телефон» общая и не меняет текущий проект. */
function lastProject(): string {
  try {
    return localStorage.getItem('desk.lastProject') ?? HOME;
  } catch {
    return HOME;
  }
}

export const clip = (s: string, n = 70) => (s.length > n ? `${s.slice(0, n - 1)}…` : s);

export const workHref = (project: string, key?: string | null) => (key ? `#/p/${project}/t/${encodeURIComponent(key)}` : `#/p/${project}`);

export function useHashRoute(): Route {
  const [route, setRoute] = useState(() => parseHash(location.hash));
  useEffect(() => {
    const onChange = () => setRoute(parseHash(location.hash));
    window.addEventListener('hashchange', onChange);
    return () => window.removeEventListener('hashchange', onChange);
  }, []);
  return route;
}
