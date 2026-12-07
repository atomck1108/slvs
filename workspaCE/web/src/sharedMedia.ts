import type { ChatItem } from '../../shared/types.ts';

/**
 * Картинки и файлы в ленте без лишних токенов: что модель показала владельцу
 * (`mcp__slvs__show_image` / `share_file`, desk-server `shared_files.rs`) и какие картинки она
 * прочитала (`Read` файла .png/.jpg/.webp/.gif — миниатюра в группе инструментов).
 * Чистые функции: тесты — `sharedMedia.test.ts`.
 */

export type ToolItem = Extract<ChatItem, { kind: 'tool' }>;

export interface SharedMedia {
  /** `image` — картинкой (превью, по нажатию — во весь экран), `file` — ссылкой «скачать». */
  shown: 'image' | 'file';
  name: string;
  url: string;
  /** Уменьшенная копия для ленты (большие PNG); нет — показывается `url`. */
  preview: string | null;
  caption: string | null;
  size: number | null;
  mime: string | null;
  note: string | null;
}

export const SHARE_TOOLS = ['mcp__slvs__show_image', 'mcp__slvs__share_file'];

/** Только адреса вложений панели: результат вызова приходит от модели-соседа, чужое не рисуем. */
const UPLOAD_URL = /^\/api\/claude\/uploads\/[^?#]+$/;

function text(v: unknown): string | null {
  return typeof v === 'string' && v.trim() ? v : null;
}

/** Что показал вызов `show_image`/`share_file`; `null` — не он, ещё идёт или ошибка. */
export function sharedMedia(item: ChatItem): SharedMedia | null {
  if (item.kind !== 'tool' || !SHARE_TOOLS.includes(item.name) || item.status !== 'ok' || !item.result) return null;
  let v: Record<string, unknown>;
  try {
    const parsed: unknown = JSON.parse(item.result);
    if (!parsed || typeof parsed !== 'object') return null;
    v = parsed as Record<string, unknown>;
  } catch {
    return null;
  }
  const url = text(v.url);
  if (!url || !UPLOAD_URL.test(url)) return null;
  const preview = text(v.preview);
  return {
    shown: v.shown === 'image' ? 'image' : 'file',
    name: text(v.name) ?? url.slice(url.lastIndexOf('/') + 1),
    url,
    preview: preview && UPLOAD_URL.test(preview) ? preview : null,
    caption: text(v.caption),
    size: typeof v.size === 'number' ? v.size : null,
    mime: text(v.mime),
    note: text(v.note),
  };
}

const IMAGE_EXT = /\.(png|jpe?g|gif|webp)$/i;

/** Путь картинки, прочитанной `Read` (успешно); иначе `null`. */
export function readImagePath(item: ChatItem): string | null {
  if (item.kind !== 'tool' || item.name !== 'Read' || item.status !== 'ok') return null;
  const input = item.input && typeof item.input === 'object' ? (item.input as Record<string, unknown>) : {};
  const p = text(input.file_path);
  return p && p.startsWith('/') && IMAGE_EXT.test(p) ? p : null;
}

/** Адрес миниатюры прочитанной картинки (desk-server `GET /api/claude/local-image`). */
export function localImageUrl(path: string): string {
  return `/api/claude/local-image?path=${encodeURIComponent(path)}`;
}
