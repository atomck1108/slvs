/**
 * Порядок «Что дальше»: сначала задачи, где агент работал последним (`lastAgentAt`), затем без
 * чатов — в прежнем порядке сервера. Порядок не скачет: пересчитывается при заходе на страницу
 * и не чаще раза в `REORDER_MS`; новые задачи до пересчёта встают в конец.
 */
export const REORDER_MS = 5 * 60_000;

export interface Frozen {
  ids: number[];
  at: number;
}

export function byLastAgent<T extends { id: number; lastAgentAt?: string }>(tasks: T[]): number[] {
  return tasks
    .map((t, i) => ({ t, i }))
    .sort((a, b) => {
      const x = a.t.lastAgentAt ?? '';
      const y = b.t.lastAgentAt ?? '';
      if (x !== y) return x < y ? 1 : -1;
      return a.i - b.i;
    })
    .map((e) => e.t.id);
}

/** Новый «замороженный» порядок: старый, если он моложе `REORDER_MS`, плюс новые задачи в конце. */
export function nextOrder<T extends { id: number; lastAgentAt?: string }>(tasks: T[], prev: Frozen | null, now: number): Frozen {
  if (!prev || now - prev.at >= REORDER_MS) return { ids: byLastAgent(tasks), at: now };
  const present = new Set(tasks.map((t) => t.id));
  const kept = prev.ids.filter((id) => present.has(id));
  const known = new Set(kept);
  const added = byLastAgent(tasks.filter((t) => !known.has(t.id)));
  if (added.length === 0 && kept.length === prev.ids.length) return prev;
  return { ids: [...kept, ...added], at: prev.at };
}

export function applyOrder<T extends { id: number }>(tasks: T[], order: Frozen): T[] {
  const pos = new Map(order.ids.map((id, i) => [id, i]));
  return [...tasks].sort((a, b) => (pos.get(a.id) ?? 1e9) - (pos.get(b.id) ?? 1e9));
}
