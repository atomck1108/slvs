// Вложения без React: вставка из буфера (картинки, файлы из Dolphin/Nautilus, пути), уменьшение
// больших скриншотов перед отправкой. Тесты — attach.test.ts (`yarn test`).

import { fmtNumber, t } from './i18n/index.ts';

/** Картинка больше — уменьшается перед отправкой (и длинная сторона больше MAX_SIDE). */
export const SHRINK_OVER = 1.5 * 1024 * 1024;
export const MAX_SIDE = 2560;
/** Больше этого модель картинку блоком не получит (только путь к файлу). */
export const MAX_INLINE = 5 * 1024 * 1024;
/** Предел одного вложения в МБ — как `MAX_FILE_MB` на сервере (`desk-claude/src/uploads.rs`). */
export const MAX_ATTACHMENT_MB = 50;
export const MAX_ATTACHMENT = MAX_ATTACHMENT_MB * 1024 * 1024;

/** «Файл больше 50 МБ: имя» — тот же текст, что у сервера. */
export function tooBig(name: string): string {
  return t('chat.attach.tooBig', { mb: MAX_ATTACHMENT_MB, name });
}

export function formatSize(bytes: number): string {
  if (bytes < 1024) return t('common.size.b', { n: bytes });
  if (bytes < 1024 * 1024) return t('common.size.kb', { n: Math.round(bytes / 1024) });
  return t('common.size.mb', { n: fmtNumber(bytes / 1024 / 1024, { minimumFractionDigits: 1, maximumFractionDigits: 1 }) });
}

/**
 * Пути из `text/uri-list`, `x-special/gnome-copied-files` (Nautilus: первая строка copy/cut) или
 * текста: `file://` с `%XX`, `file://localhost/…`, абсолютные пути. Пусто, если хоть одна непустая
 * строка не путь — значит, это обычный текст, его вставляет браузер.
 */
export function parseUriList(text: string): string[] {
  const out: string[] = [];
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith('#') || line === 'copy' || line === 'cut') continue;
    if (line.startsWith('file://')) {
      let rest = line.slice('file://'.length);
      if (rest.startsWith('localhost/')) rest = rest.slice('localhost'.length);
      if (!rest.startsWith('/')) return [];
      try {
        out.push(decodeURIComponent(rest));
      } catch {
        return [];
      }
    } else if (line.startsWith('/') && !line.includes('\t') && line.length < 4096) out.push(line);
    else return [];
  }
  return out;
}

/** Что делать с картинкой: оставить как есть или уменьшить до (w × h). */
export function shrinkPlan(size: number, width: number, height: number, type: string): { width: number; height: number } | null {
  if (!/^image\/(png|jpeg|webp)$/.test(type)) return null;
  const scale = Math.min(1, MAX_SIDE / Math.max(width, height, 1));
  if (size <= SHRINK_OVER && scale === 1) return null;
  return { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)) };
}

/** Пометка у пузыря: «7,4 МБ → 1,2 МБ (2560×1440)». */
export function shrinkNote(before: number, after: number, width: number, height: number, resized: boolean): string {
  return t('chat.attach.shrunk', { before: formatSize(before), after: formatSize(after), size: resized ? ` (${width}×${height})` : '' });
}

/** Типы буфера, по которым понятно: там файлы, а не текст. */
export const FILE_LIST_TYPES = ['text/uri-list', 'x-special/gnome-copied-files', 'application/x-kde-cutselection'];

export type PasteKind =
  /** Есть File-объекты (картинка из браузера, Spectacle, файлы, если WebKit их отдал). */
  | { kind: 'files'; files: File[] }
  /** Файлы списком путей: их читает сервер (`/api/local-file`). */
  | { kind: 'paths'; paths: string[] }
  /** Обычный текст — вставит браузер. */
  | { kind: 'text' }
  /** Пусто: WebKit ничего не отдал — читать системный буфер (`/api/local-clipboard`). */
  | { kind: 'empty' };

/** Минимум от DataTransfer, нужный разбору (в тестах — подделка). */
export interface ClipboardLike {
  items?: ArrayLike<{ kind: string; type: string; getAsFile(): File | null }>;
  files?: ArrayLike<File>;
  types: readonly string[];
  getData(type: string): string;
}

/** Разбор события вставки; вызывать синхронно в обработчике (данные буфера живут только в нём). */
export function classifyPaste(data: ClipboardLike): PasteKind {
  const files: File[] = [];
  for (const it of Array.from(data.items ?? [])) {
    if (it.kind === 'file') {
      const f = it.getAsFile();
      if (f) files.push(f);
    }
  }
  if (!files.length) files.push(...Array.from(data.files ?? []));
  if (files.length) return { kind: 'files', files };
  let fileList = false;
  for (const t of FILE_LIST_TYPES) {
    if (data.types.includes(t)) {
      fileList = true;
      const paths = parseUriList(data.getData(t));
      if (paths.length) return { kind: 'paths', paths };
    }
  }
  // WebKitGTK объявляет text/uri-list (Dolphin: «Копировать»), а getData отдаёт пусто; картинка или
  // «Files» без самих файлов — то же. Это не текст: файлы читает сервер из системного буфера.
  if ((fileList || data.types.includes('Files') || data.types.some((t) => t.startsWith('image/'))) && !data.types.includes('text/plain')) return { kind: 'empty' };
  const text = data.types.includes('text/plain') ? data.getData('text/plain') : '';
  if (text) {
    // Текстом — только file://-ссылки (так отдают файлы некоторые менеджеры). Голый «/путь» —
    // обычный текст: его часто вставляют в разговор, а не прикладывают.
    const paths = text.trim().startsWith('file://') ? parseUriList(text) : [];
    return paths.length ? { kind: 'paths', paths } : { kind: 'text' };
  }
  if (data.types.some((t) => t.startsWith('text/'))) return { kind: 'text' };
  return { kind: 'empty' };
}

/** Перетаскивают файлы (а не текст или карточку доски): Files или список file://-ссылок. */
export function isFileDrag(types: readonly string[]): boolean {
  return types.includes('Files') || types.includes('text/uri-list') || types.includes('application/x-kde4-urilist');
}

export type DropKind = { kind: 'files'; files: File[] } | { kind: 'paths'; paths: string[] } | { kind: 'none' };

/**
 * Что бросили: файлы (DataTransfer.files) или пути из `text/uri-list` (Dolphin в WebKitGTK может
 * отдать только ссылки file://) — их читает сервер. Ссылки http — не файлы, их не трогаем.
 */
export function classifyDrop(data: { files?: ArrayLike<File>; types: readonly string[]; getData(type: string): string }): DropKind {
  const files = Array.from(data.files ?? []);
  if (files.length) return { kind: 'files', files };
  const uriTypes = ['text/uri-list', 'application/x-kde4-urilist'].filter((t) => data.types.includes(t));
  for (const t of uriTypes) {
    const paths = parseUriList(data.getData(t));
    if (paths.length) return { kind: 'paths', paths };
  }
  // WebKitGTK 2.54: файл из другого окна приходит без files и с пустым text/uri-list — ссылка file://
  // есть только в text/html (`<a>file:///…</a>`, без href). Берём её оттуда, но только у броска ссылок.
  if (uriTypes.length) {
    for (const t of ['text/html', 'text/plain']) {
      if (!data.types.includes(t)) continue;
      const uris = data.getData(t).replace(/&amp;/g, '&').match(/file:\/\/[^\s"'<>]+/g);
      const paths = uris ? parseUriList([...new Set(uris)].join('\n')) : [];
      if (paths.length) return { kind: 'paths', paths };
    }
  }
  return { kind: 'none' };
}

/** Ответ буфера обмена (команда окна `read_clipboard` и `POST /api/local-clipboard`). */
export interface ClipboardReply {
  files: { name: string; mime: string; data: string }[];
  text: string;
}

export type Invoke = (cmd: string) => Promise<unknown>;

/** Команды окна S.L.V.S. (Tauri); в браузере и на телефоне их нет. */
export function tauriInvoke(): Invoke | null {
  if (typeof window === 'undefined') return null;
  const internals = (window as unknown as { __TAURI_INTERNALS__?: { invoke?: Invoke } }).__TAURI_INTERNALS__;
  const invoke = internals?.invoke;
  return typeof invoke === 'function' ? (cmd) => invoke(cmd) : null;
}

function normalizeReply(d: unknown): ClipboardReply {
  const r = (d ?? {}) as { files?: ClipboardReply['files']; text?: string };
  return { files: Array.isArray(r.files) ? r.files : [], text: typeof r.text === 'string' ? r.text : '' };
}

/**
 * Системный буфер: сначала команда окна (буфер читает само приложение, без wl-paste/xclip), не
 * вышло или окна нет — сервер. Не вышло ничем — ошибка с причинами обоих.
 */
export async function fetchSystemClipboard(invoke: Invoke | null, fetchFn: typeof fetch): Promise<ClipboardReply> {
  let windowError = '';
  if (invoke) {
    try {
      return normalizeReply(await invoke('read_clipboard'));
    } catch (err) {
      windowError = err instanceof Error ? err.message : String(err);
    }
  }
  const res = await fetchFn('/api/local-clipboard', { method: 'POST' });
  const data = (await res.json().catch(() => null)) as { error?: string } | null;
  if (!res.ok) {
    const server = data?.error ?? t('chat.attach.clipboardHttp', { status: res.status });
    throw new Error(windowError ? t('chat.attach.windowServer', { window: windowError, server }) : server);
  }
  return normalizeReply(data);
}

/** Вложений за один запрос к серверу (`uploads.rs`, `MAX_FILES`): больше — пачками заранее. */
export const UPLOAD_BATCH = 10;
/** Файлов в одном сообщении чата (`MAX_MESSAGE_FILES` на сервере). */
export const MAX_MESSAGE_FILES = 100;
/**
 * Пачка в base64 — не больше 96 МБ символов: тело запроса сервер принимает до ~101 МБ
 * (`MAX_BODY` в `desk-server/src/uploads.rs`), остаток — на текст сообщения. Файл в 50 МБ
 * (~67 МБ в base64) идёт пачкой один или с мелкими.
 */
export const BATCH_CHARS = 96 * 1024 * 1024;

/** Разбить вложения на пачки: не больше `max` файлов и `maxChars` символов base64 в пачке. */
export function uploadBatches<T extends { data: string }>(list: T[], max = UPLOAD_BATCH, maxChars = BATCH_CHARS): T[][] {
  const out: T[][] = [];
  let cur: T[] = [];
  let chars = 0;
  for (const a of list) {
    if (cur.length && (cur.length >= max || chars + a.data.length > maxChars)) {
      out.push(cur);
      cur = [];
      chars = 0;
    }
    cur.push(a);
    chars += a.data.length;
  }
  if (cur.length) out.push(cur);
  return out;
}
