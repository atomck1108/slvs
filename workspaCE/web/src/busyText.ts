import type { BusyStatus } from '../../shared/types.ts';
import { plural } from './format.ts';

/** Подсказка счётчика запросов в обработке: всего и по проектам, агенты и кураторы отдельно. */
export function busyTitle(busy: BusyStatus | null): string {
  if (!busy) return 'Запросы в обработке: проверяю…';
  if (!busy.total) return 'Запросы в обработке: никто не работает';
  const lines = busy.projects.map((p) => {
    const parts: string[] = [];
    if (p.agents) parts.push(plural(p.agents, 'агент', 'агента', 'агентов'));
    if (p.curators) parts.push(plural(p.curators, 'куратор', 'куратора', 'кураторов'));
    return `${p.name}: ${parts.join(', ')}`;
  });
  return [`Запросы в обработке: ${busy.total}`, ...lines].join('\n');
}
