// Черновики чатов: неотправленный текст и вложения поля ввода — у каждого чата свои (куратор проекта,
// чат агента задачи доски, чат задачи Redmine). Переживают смену чата и проекта, перезагрузку страницы,
// перезапуск окна и панели. Текст и уже загруженные вложения — в localStorage (он же список черновиков),
// файлы, ещё не отправленные, — в IndexedDB. Отправка очищает черновик; черновик задачи доски уходит,
// когда задача в Done или удалена (`staleBoardDrafts`, `app/useDraftSweep.ts`).
import type { AgtxTask, ChatAttachment } from '../../shared/types.ts';
import { MAX_ATTACHMENT, MAX_MESSAGE_FILES } from './attach.ts';

const PREFIX = 'desk.draft.v1:';
const DB = 'slvs-drafts';
const STORE = 'files';

/** Чат: проект и ключ задачи (`null` — куратор / общий чат проекта). */
export function draftId(project: string, taskKey: string | null): string {
  return `${project}\n${taskKey ?? ''}`;
}

export function parseDraftId(id: string): { project: string; key: string | null } {
  const i = id.indexOf('\n');
  const key = id.slice(i + 1);
  return { project: id.slice(0, i), key: key || null };
}

export interface StoredDraft {
  text: string;
  /** Вложения, уже загруженные на сервер (возврат неотправленного сообщения). */
  kept: ChatAttachment[];
  /** Сколько файлов ждёт в IndexedDB. */
  files: number;
}

const EMPTY: StoredDraft = { text: '', kept: [], files: 0 };

export function readDraft(id: string): StoredDraft {
  try {
    const raw = localStorage.getItem(PREFIX + id);
    if (!raw) return EMPTY;
    const d = JSON.parse(raw) as Partial<StoredDraft>;
    return { text: typeof d.text === 'string' ? d.text : '', kept: Array.isArray(d.kept) ? d.kept : [], files: typeof d.files === 'number' ? d.files : 0 };
  } catch {
    return EMPTY;
  }
}

/**
 * Черновики задач, ушедших в Done или удалённых: открытый ещё чат такой задачи не пишет черновик заново
 * (последний текст уходящего поля), пока чат этой задачи не откроют снова (`reviveDraft`).
 */
const retired = new Set<string>();

/** Чат открыли: его черновик снова пишется (задачу могли вернуть из Done и продолжить разговор). */
export function reviveDraft(id: string): void {
  retired.delete(id);
}

/** Записать часть черновика; пустой целиком — убрать. */
export function writeDraft(id: string, part: Partial<StoredDraft>): void {
  if (retired.has(id)) return;
  const d = { ...readDraft(id), ...part };
  try {
    if (!d.text.trim() && !d.kept.length && !d.files) localStorage.removeItem(PREFIX + id);
    else localStorage.setItem(PREFIX + id, JSON.stringify(d));
  } catch {
    // Хранилище переполнено или недоступно — черновик живёт, пока открыт чат.
  }
}

/** Событие окна: открытое поле этого чата берёт предложенный текст (`offerDraft`). */
export const DRAFT_OFFER_EVENT = 'desk-draft-offer';

/**
 * Предложить текст полю ввода чата (мастер первого запуска — первое сообщение куратору): пустой
 * черновик получает его; уже открытое поле этого чата — тоже, если в нём ничего не набрано.
 * Не отправляется: человек сам правит и жмёт «Отправить».
 */
export function offerDraft(id: string, text: string): void {
  if (!readDraft(id).text.trim()) writeDraft(id, { text });
  window.dispatchEvent(new CustomEvent(DRAFT_OFFER_EVENT, { detail: { id, text } }));
}

/** Все чаты с черновиком (по записям localStorage). */
export function draftIds(): string[] {
  const out: string[] = [];
  try {
    for (let i = 0; i < localStorage.length; i++) {
      const k = localStorage.key(i);
      if (k?.startsWith(PREFIX)) out.push(k.slice(PREFIX.length));
    }
  } catch {
    // нет хранилища — нет черновиков
  }
  return out;
}

let dbOpen: Promise<IDBDatabase | null> | null = null;
function db(): Promise<IDBDatabase | null> {
  dbOpen ??= new Promise((resolve) => {
    try {
      const req = indexedDB.open(DB, 1);
      req.onupgradeneeded = () => req.result.createObjectStore(STORE);
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => resolve(null);
    } catch {
      resolve(null);
    }
  });
  return dbOpen;
}

function tx<T>(mode: IDBTransactionMode, run: (s: IDBObjectStore) => IDBRequest<T>): Promise<T | null> {
  return db().then(
    (d) =>
      new Promise<T | null>((resolve) => {
        if (!d) return resolve(null);
        try {
          const req = run(d.transaction(STORE, mode).objectStore(STORE));
          req.onsuccess = () => resolve(req.result);
          req.onerror = () => resolve(null);
        } catch {
          resolve(null);
        }
      }),
  );
}

/** Файлы черновика (в порядке добавления). */
export async function readDraftFiles(id: string): Promise<File[]> {
  const v = await tx('readonly', (s) => s.get(id) as IDBRequest<unknown>);
  return Array.isArray(v) ? v.filter((f): f is File => f instanceof Blob && typeof (f as File).name === 'string') : [];
}

/** Файлы, что сохраняются в черновик: те, что можно отправить (лимиты `attach.ts`). */
export function storableFiles(files: File[]): File[] {
  return files.filter((f) => f.size <= MAX_ATTACHMENT).slice(0, MAX_MESSAGE_FILES);
}

/** Очередь записей файлов по чату: последняя запись — последнее состояние поля. */
const fileWrites = new Map<string, Promise<unknown>>();

function queueFiles(id: string, keep: File[]): Promise<void> {
  const prev = fileWrites.get(id) ?? Promise.resolve();
  const next = prev.then(() => tx<unknown>('readwrite', (s) => (keep.length ? s.put(keep, id) : s.delete(id)) as IDBRequest<unknown>));
  fileWrites.set(id, next);
  return next.then(() => undefined);
}

export function writeDraftFiles(id: string, files: File[]): Promise<void> {
  if (retired.has(id)) return Promise.resolve();
  const keep = storableFiles(files);
  writeDraft(id, { files: keep.length });
  return queueFiles(id, keep);
}

/** Убрать черновик чата целиком; `retire` — чат задачи кончился (см. `retired`). */
export function dropDraft(id: string, retire = false): Promise<void> {
  if (retire) retired.add(id);
  try {
    localStorage.removeItem(PREFIX + id);
  } catch {
    // нет хранилища
  }
  return queueFiles(id, []);
}

/**
 * Черновики чатов задач доски проекта, которым больше не место: задача в Done или её нет на доске.
 * `tasks` — полный список задач доски (без ошибки чтения: иначе не трогаем ничего).
 */
export function staleBoardDrafts(ids: string[], project: string, tasks: Pick<AgtxTask, 'id' | 'status'>[]): string[] {
  const live = new Set(tasks.filter((t) => t.status !== 'done').map((t) => `board:${t.id}`));
  return ids.filter((id) => {
    const { project: p, key } = parseDraftId(id);
    return p === project && !!key?.startsWith('board:') && !live.has(key);
  });
}
