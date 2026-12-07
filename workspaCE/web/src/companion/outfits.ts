// Наряды и фоны компаньона (`companion/wardrobe.rs`): что грузить. Чистые функции без three.js
// (тест: companion.test.ts). Встроенной модели нет: наряды — только `.vrm`, загруженные владельцем.

import type { CompanionSettings } from '../../../shared/types.ts';

/** Встроенные фоны полноэкранного режима (CSS-градиенты в Companion.css) — то же в `wardrobe.rs`. */
export const BUILTIN_BACKGROUNDS = ['default', 'sunset', 'night', 'sakura', 'sky'] as const;

export const BACKGROUND_LABELS: Record<string, string> = { default: 'Обычный', sunset: 'Закат', night: 'Ночь', sakura: 'Сакура', sky: 'Небо' };

export interface ModelSource {
  url: string;
  /** Меняется — модель перезагружается. */
  key: string;
}

/** Модель действующего наряда; неизвестный — первая доступная, моделей нет — `null`. */
export function outfitSource(s: Pick<CompanionSettings, 'outfit' | 'outfits'>): ModelSource | null {
  const o = s.outfits.find((x) => x.name === s.outfit) ?? s.outfits.find((x) => x.kind !== 'builtin');
  if (!o || o.kind === 'builtin') return null;
  const v = encodeURIComponent(`${o.name}:${o.size ?? 0}`);
  if (o.kind === 'custom') return { url: `/api/companion/model?v=${v}`, key: `custom:${v}` };
  return { url: `/api/companion/outfits/${encodeURIComponent(o.name)}?v=${v}`, key: `uploaded:${v}` };
}

/** Фон полноэкранного режима: класс встроенного или картинка своего. */
export function backgroundOf(s: Pick<CompanionSettings, 'background' | 'backgrounds'>): { className: string; image?: string } {
  const b = s.backgrounds.find((x) => x.name === s.background);
  if (!b || b.kind === 'builtin') return { className: `companion-bg-${b ? b.name : 'default'}` };
  return { className: 'companion-bg-image', image: `/api/companion/backgrounds/${encodeURIComponent(b.name)}?v=${b.size ?? 0}` };
}
