/** Когда фронт перечитывает список моделей CLIProxy без перезагрузки страницы. */
import type { DeskEvent } from '../../shared/types.ts';

/** Провайдер исчерпан или ожил (`provider-health`); CLIProxy (пере)запущен, поднят сторожем или
 * подключён провайдер — сервер уже перечитал кэш (`models-changed`). */
export function refreshesModels(e: DeskEvent): boolean {
  return e.type === 'provider-health' || e.type === 'models-changed';
}

/** Вкладку «CLIProxy» (состояние, провайдеры, модели) обновляет только перезапуск и смена провайдеров. */
export function refreshesCliproxy(e: DeskEvent): boolean {
  return e.type === 'models-changed';
}
