/** Когда фронт перечитывает списки проектов без перезагрузки страницы. */
import type { DeskEvent } from '../../shared/types.ts';

/** Проект добавлен, изменён, удалён или переставлен (здесь или в другой вкладке): сервер уже собрал
 * новый конфиг (`projects-changed`) — переключатель, доска и настройки перечитываются сразу. */
export function refreshesProjects(e: DeskEvent): boolean {
  return e.type === 'projects-changed';
}
