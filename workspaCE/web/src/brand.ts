/**
 * Знак и надпись S.L.V.S. в шапке (`app/Topbar.tsx`) — вход в сам проект S.L.V.S.
 * На ПК проект не висит в списке проектов: пока по названию не кликнули, он в панели не открывается.
 */
export const SELF_PROJECT = 'slvs';

/** Куда ведёт клик по знаку: страница проекта S.L.V.S.; без такого проекта — адрес без проекта (панель сама ведёт на проект с Redmine или первый). */
export function brandHref(ids: string[] | null): string {
  return ids?.includes(SELF_PROJECT) ? `#/p/${SELF_PROJECT}` : '#/tasks';
}

/** Список проектов в шапке: на ПК без S.L.V.S. (вход — знак), на телефоне — как есть. */
export function switcherProjects<T extends { id: string }>(projects: T[], client: { remote: boolean }): T[] {
  if (client.remote) return projects;
  return projects.filter((p) => p.id !== SELF_PROJECT);
}
