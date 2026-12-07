/** Стиль общения куратора и агентов с владельцем: чистые помощники карточки настроек (`desk-rs/.../board/style.rs`). */

export interface CommStyle {
  curator?: string;
  agents?: string;
}

/** Узел `{ curator, agents }` из настроек: чужое значение — пусто. */
export function readStyle(v: unknown): { curator: string; agents: string } {
  const o = v && typeof v === 'object' ? (v as Record<string, unknown>) : {};
  const s = (x: unknown) => (typeof x === 'string' ? x : '');
  return { curator: s(o.curator), agents: s(o.agents) };
}

/** Что отправить на сервер: строки обрезаны, пустые убраны; ничего не задано — null (ключ убрать). */
export function styleBody(curator: string, agents: string): CommStyle | null {
  const out: CommStyle = {};
  if (curator.trim()) out.curator = curator.trim();
  if (agents.trim()) out.agents = agents.trim();
  return Object.keys(out).length ? out : null;
}

/**
 * Действующие стили, как их собирает сервер: куратор — свой стиль проекта, иначе общий; агенты —
 * стиль агентов проекта, иначе стиль куратора проекта, иначе общий агентов, иначе общий куратора.
 */
export function effectiveStyle(project: unknown, global: unknown): { curator: string; agents: string } {
  const p = readStyle(project);
  const g = readStyle(global);
  const pick = (...xs: string[]) => xs.map((x) => x.trim()).find((x) => x) ?? '';
  return { curator: pick(p.curator, g.curator), agents: pick(p.agents, p.curator, g.agents, g.curator) };
}
