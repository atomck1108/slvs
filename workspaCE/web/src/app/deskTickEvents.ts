/** Какие события панели перечитывают открытый проект (общий `tick`: доска, прогресс, задачи, расход). */
import type { DeskEvent } from '../../../shared/types.ts';

/**
 * Только события доски и задач (`desk-server/src/types.rs::DeskEvent`): задачи изменились (vault, git,
 * Claude, Redmine, доска), доска подключилась, задача сменила состояние, у куратора новая сессия
 * (она в `BoardState.curator`), сменился конфиг проектов (политика git, слоты агентов, колонки).
 * Остальные — approval, claude-stop, failover, модели, MCP, события сборки — перечитывают свои карточки сами. Событие другого проекта открытый не трогает.
 */
export function bumpsProjectTick(event: DeskEvent, openProject: string | undefined): boolean {
  switch (event.type) {
    case 'tasks-changed':
      return !event.project || event.project === openProject;
    case 'projects-changed':
      return true;
    case 'board-changed':
    case 'board-pulse':
    case 'curator-session':
      return event.project === openProject;
    default:
      return false;
  }
}
