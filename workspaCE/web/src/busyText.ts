import type { BusyStatus } from '../../shared/types.ts';
import { t } from './i18n/index.ts';

/** Подсказка счётчика запросов в обработке: всего и по проектам, агенты и кураторы отдельно. */
export function busyTitle(busy: BusyStatus | null): string {
  if (!busy) return t('board.busy.checking');
  if (!busy.total) return t('board.busy.idle');
  const lines = busy.projects.map((p) => {
    const parts: string[] = [];
    if (p.agents) parts.push(t('board.busy.agents', { n: p.agents }));
    if (p.curators) parts.push(t('board.busy.curators', { n: p.curators }));
    return `${p.name}: ${parts.join(', ')}`;
  });
  return [t('board.busy.total', { n: busy.total }), ...lines].join('\n');
}
