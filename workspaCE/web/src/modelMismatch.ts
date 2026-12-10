/** Модель, на которую CLI на самом деле шлёт запросы, не совпала с выбранной в чате. */
import { t } from './i18n/index.ts';

/** Маршрут модели: `cursor/…`, `bothub/…`, подписка Claude (`opus`, `claude-…`) или другое. */
export function modelRouteOf(id: string | null | undefined): string {
  const m = (id ?? '').trim().toLowerCase();
  if (!m || m === 'default' || m === 'opusplan') return 'claude';
  const slash = m.indexOf('/');
  if (slash > 0) {
    const route = m.slice(0, slash);
    return route === 'cursor' || route === 'bothub' ? route : route === 'anthropic' ? 'bothub' : 'other';
  }
  return /^(claude|opus|sonnet|haiku|fable)/.test(m) ? 'claude' : 'other';
}

/** Текст предупреждения или `null`: процесс запущен на другой стороне (слоты окружения), или
 * провайдер отвечает моделью другого маршрута. */
export function modelMismatch(s: { model: string | null; launchModel?: string; reportedModel?: string } | null | undefined): string | null {
  if (!s?.model) return null;
  const route = modelRouteOf(s.model);
  if (s.launchModel && modelRouteOf(s.launchModel) !== route) {
    return t('chat.mismatch.launch', { model: s.launchModel });
  }
  if (s.reportedModel && /^(cursor|bothub)\//i.test(s.reportedModel) && modelRouteOf(s.reportedModel) !== route) {
    return t('chat.mismatch.reported', { reported: s.reportedModel, model: s.model });
  }
  return null;
}
