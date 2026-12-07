import { useEffect, useRef, useState, type ClipboardEvent, type DragEvent } from 'react';
import { Icon } from './Icon.tsx';
import { classifyDrop, classifyPaste, fetchSystemClipboard, formatSize, isFileDrag, MAX_INLINE, MAX_MESSAGE_FILES, shrinkNote, shrinkPlan, tauriInvoke, uploadBatches } from '../attach.ts';
import { api } from '../api.ts';

export { formatSize };

/** Предел одного файла — как на сервере. */
export const MAX_ATTACHMENT = 25 * 1024 * 1024;

export interface PendingFile {
  id: string;
  file: File;
  preview: string | null;
}

export interface AttachmentPayload {
  name: string;
  mime: string;
  data: string;
  /** Что случилось по дороге («уменьшена: 7,4 МБ → 1,2 МБ») — видно у пузыря. */
  note?: string;
}

/**
 * Вложения сообщения чата. До 10 файлов (и одной пачкой по размеру) — как раньше, в теле
 * сообщения. Больше — пачками заранее в `POST /api/claude/uploads/:pid`, а сообщение одно: со
 * ссылками (`uploaded`). Модель получает всё одним ходом; картинок блоками — до 20 (`uploads.rs`).
 */
export async function messageFiles(projectId: string, list: AttachmentPayload[]): Promise<{ attachments?: AttachmentPayload[]; uploaded?: string[] }> {
  if (list.length > MAX_MESSAGE_FILES) throw new Error(`Не больше ${MAX_MESSAGE_FILES} файлов в сообщении (выбрано ${list.length})`);
  const batches = uploadBatches(list);
  if (batches.length <= 1) return { attachments: list };
  const uploaded: string[] = [];
  for (const batch of batches) {
    const r = await api<{ files: { url: string }[] }>(`/api/claude/uploads/${encodeURIComponent(projectId)}`, { json: { attachments: batch } });
    uploaded.push(...r.files.map((f) => f.url));
  }
  return { uploaded };
}

function encode(canvas: HTMLCanvasElement, type: string, quality?: number): Promise<Blob | null> {
  return new Promise((resolve) => canvas.toBlob((b) => resolve(b), type, quality));
}

/**
 * Большой скриншот — меньше перед отправкой: длинная сторона до 2560, WebP (или JPEG, если WebKit
 * не умеет WebP) с качеством 0,85; небольшие PNG остаются PNG — у текста интерфейса чёткие края.
 * Не вышло (нет canvas, битая картинка) — файл как есть.
 */
export async function shrinkImage(file: File): Promise<{ file: File; note?: string }> {
  if (!/^image\/(png|jpeg|webp)$/.test(file.type) || typeof createImageBitmap !== 'function') return { file };
  let bmp: ImageBitmap;
  try {
    bmp = await createImageBitmap(file);
  } catch {
    return { file };
  }
  try {
    const plan = shrinkPlan(file.size, bmp.width, bmp.height, file.type);
    if (!plan) return { file };
    const resized = plan.width !== bmp.width || plan.height !== bmp.height;
    const canvas = document.createElement('canvas');
    canvas.width = plan.width;
    canvas.height = plan.height;
    const ctx = canvas.getContext('2d');
    if (!ctx) return { file };
    const draw = (background: boolean) => {
      ctx.clearRect(0, 0, plan.width, plan.height);
      if (background) {
        ctx.fillStyle = '#fff';
        ctx.fillRect(0, 0, plan.width, plan.height);
      }
      ctx.imageSmoothingQuality = 'high';
      ctx.drawImage(bmp, 0, 0, plan.width, plan.height);
    };
    draw(false);
    let blob: Blob | null = null;
    if (file.type === 'image/png') {
      blob = await encode(canvas, 'image/png');
      if (blob && blob.size > 1.5 * 1024 * 1024) blob = null;
    }
    if (!blob) {
      blob = await encode(canvas, 'image/webp', 0.85);
      if (!blob || blob.type !== 'image/webp') {
        draw(true);
        blob = await encode(canvas, 'image/jpeg', 0.85);
      }
    }
    if (!blob || blob.size >= file.size) return { file };
    const ext = blob.type === 'image/png' ? 'png' : blob.type === 'image/webp' ? 'webp' : 'jpg';
    const name = (file.name || 'вставка.png').replace(/\.[A-Za-z0-9]+$/, '') + `.${ext}`;
    return {
      file: new File([blob], name, { type: blob.type, lastModified: file.lastModified }),
      note: shrinkNote(file.size, blob.size, plan.width, plan.height, resized),
    };
  } finally {
    bmp.close();
  }
}

/** Файл → вложение; картинки сначала уменьшаются ([`shrinkImage`]). */
export async function prepareAttachment(file: File): Promise<AttachmentPayload> {
  const { file: ready, note } = await shrinkImage(file);
  const payload = await fileToAttachment(ready);
  let extra: string | undefined;
  if (ready.type.startsWith('image/') && ready.size > MAX_INLINE) extra = `${formatSize(ready.size)} — больше 5 МБ, модель получит только путь к файлу`;
  const all = [note, extra].filter(Boolean).join('; ');
  return all ? { ...payload, note: all } : payload;
}

/** Файлы с этого компьютера по путям (вставка из Dolphin/Nautilus): их читает сервер. */
export async function filesFromPaths(paths: string[]): Promise<File[]> {
  const out: File[] = [];
  for (const path of paths) {
    const res = await fetch('/api/local-file', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ path }),
    });
    const data = (await res.json().catch(() => null)) as { error?: string; name: string; mime: string; data: string } | null;
    if (!res.ok || !data) throw new Error(data?.error ?? `Не прочитать ${path}: HTTP ${res.status}`);
    out.push(base64File(data.name, data.mime, data.data));
  }
  return out;
}

function base64File(name: string, mime: string, data: string): File {
  const bin = atob(data);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return new File([bytes], name, { type: mime });
}

/**
 * Системный буфер обмена, когда WebKit ничего не отдал: в окне S.L.V.S. — командой окна
 * `read_clipboard` (без wl-paste/xclip), иначе (и если команда не сработала) — через сервер.
 */
export async function readSystemClipboard(): Promise<{ files: File[]; text: string }> {
  const reply = await fetchSystemClipboard(tauriInvoke(), fetch);
  return { files: reply.files.map((f) => base64File(f.name, f.mime, f.data)), text: reply.text };
}

/**
 * Обработчик вставки для поля с вложениями. Файлы и картинки (items, files), списки файлов
 * (text/uri-list, gnome-copied-files), пустой буфер — системный буфер через сервер. Обычный текст
 * вставляет браузер. Ничего не нашлось — сообщение, а не тишина.
 */
export function handlePaste(e: ClipboardEvent, add: (files: File[]) => void | Promise<void>, onError: (text: string) => void) {
  const what = classifyPaste(e.clipboardData);
  if (what.kind === 'text') return;
  e.preventDefault();
  const run = async () => {
    try {
      let files: File[];
      if (what.kind === 'files') files = what.files;
      else if (what.kind === 'paths') files = await filesFromPaths(what.paths);
      else {
        const clip = await readSystemClipboard();
        files = clip.files;
        if (!files.length && clip.text) {
          // Текст, который WebKit не отдал странице, — вставить в поле самому.
          const target = e.target as HTMLElement | null;
          target?.focus?.();
          if (!document.execCommand('insertText', false, clip.text)) onError('Текст из буфера не вставился');
          return;
        }
        if (!files.length) {
          onError('В буфере обмена нет картинки или файла (панель видит text/uri-list, image/* и gnome-copied-files)');
          return;
        }
      }
      await add(files);
    } catch (err) {
      onError(`Вставка не удалась: ${err instanceof Error ? err.message : String(err)}`);
    }
  };
  void run();
}

/**
 * Бросок файлов: DataTransfer.files или ссылки file:// из `text/uri-list` (Dolphin в WebKitGTK) —
 * их читает сервер. Вызывать синхронно в обработчике drop (данные живут только в нём).
 */
export function handleDrop(dt: DataTransfer, add: (files: File[]) => void | Promise<void>, onError: (text: string) => void): boolean {
  const what = classifyDrop(dt);
  if (what.kind === 'none') return false;
  const run = async () => {
    try {
      await add(what.kind === 'files' ? what.files : await filesFromPaths(what.paths));
    } catch (err) {
      onError(`Не приложить: ${err instanceof Error ? err.message : String(err)}`);
    }
  };
  void run();
  return true;
}

/** Куда класть файлы, брошенные на панель чата мимо поля ввода (поле ввода панели регистрирует себя). */
let panelDrop: ((files: File[]) => void) | null = null;
export function setPanelDropTarget(fn: ((files: File[]) => void) | null): void {
  panelDrop = fn;
}

let guardInstalled = false;
/**
 * Страница никогда не открывает брошенный файл вместо себя (WebKitGTK уводит окно на file://, Tauri
 * открывает его в системе): dragover и drop с файлами отменяются на всём документе. Бросок на
 * панель чата мимо поля ввода прикладывает файлы к сообщению. Перетаскивание карточек доски — на
 * событиях указателя, его это не задевает.
 */
export function installDropGuard(onError: (text: string) => void = () => {}): void {
  if (guardInstalled || typeof document === 'undefined') return;
  guardInstalled = true;
  document.addEventListener('dragover', (e) => {
    if (!e.dataTransfer || !isFileDrag(e.dataTransfer.types)) return;
    e.preventDefault();
    const onPanel = (e.target as Element | null)?.closest?.('.claude') && panelDrop;
    e.dataTransfer.dropEffect = onPanel ? 'copy' : 'none';
  });
  document.addEventListener('drop', (e) => {
    if (!e.dataTransfer || !isFileDrag(e.dataTransfer.types)) return;
    // Поле ввода (или форма с вложениями) уже взяло файлы.
    if (e.defaultPrevented) return;
    e.preventDefault();
    const target = panelDrop;
    if (target && (e.target as Element | null)?.closest?.('.claude')) handleDrop(e.dataTransfer, target, onError);
  });
}

/** Файл → { name, mime, data(base64) } для запросов с вложениями. */
export function fileToAttachment(file: File): Promise<AttachmentPayload> {
  if (file.size > MAX_ATTACHMENT) return Promise.reject(new Error(`Файл больше 25 МБ: ${file.name}`));
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result ?? '');
      resolve({ name: file.name || 'вставка.png', mime: file.type, data: url.slice(url.indexOf(',') + 1) });
    };
    reader.onerror = () => reject(new Error(`Не прочитать файл: ${file.name}`));
    reader.readAsDataURL(file);
  });
}

/**
 * Снимок содержимого сразу при выборе: файл, который ещё пишется (журнал игры, лог),
 * меняется на диске, и браузер потом отказывается его читать (NotReadableError).
 */
export async function snapshotFiles(list: FileList | File[] | null | undefined, onError: (text: string) => void): Promise<File[]> {
  const picked = Array.from(list ?? []).filter((f) => f.size > 0);
  const out = await Promise.all(
    picked.map(async (file) => {
      try {
        return new File([await file.arrayBuffer()], file.name, { type: file.type, lastModified: file.lastModified });
      } catch {
        onError(`Не прочитать файл: ${file.name}`);
        return null;
      }
    }),
  );
  return out.filter((f): f is File => f !== null);
}

export function toPending(file: File): PendingFile {
  return {
    id: `${file.name}:${file.size}:${Math.random().toString(36).slice(2)}`,
    file,
    preview: file.type.startsWith('image/') ? URL.createObjectURL(file) : null,
  };
}

/** Вложения формы: выбор, перетаскивание, вставка. */
export function useAttachments(onError: (text: string) => void) {
  const [files, setFiles] = useState<PendingFile[]>([]);
  const [dragging, setDragging] = useState(false);
  const dragDepth = useRef(0);
  const current = useRef(files);
  current.current = files;
  // Закрыли форму, не отправив, — превью больше не нужны.
  useEffect(
    () => () => {
      for (const f of current.current) if (f.preview) URL.revokeObjectURL(f.preview);
    },
    [],
  );

  const add = async (list: FileList | File[] | null | undefined) => {
    const incoming = await snapshotFiles(list, onError);
    if (incoming.length) setFiles((prev) => [...prev, ...incoming.map(toPending)]);
  };
  const remove = (id: string) =>
    setFiles((prev) => {
      const f = prev.find((x) => x.id === id);
      if (f?.preview) URL.revokeObjectURL(f.preview);
      return prev.filter((x) => x.id !== id);
    });
  const clear = () =>
    setFiles((prev) => {
      for (const f of prev) if (f.preview) URL.revokeObjectURL(f.preview);
      return [];
    });
  const payload = () => Promise.all(files.map((f) => prepareAttachment(f.file)));

  const dropProps = {
    onDragEnter: (e: DragEvent) => {
      if (!isFileDrag(e.dataTransfer.types)) return;
      e.preventDefault();
      dragDepth.current++;
      setDragging(true);
    },
    onDragOver: (e: DragEvent) => {
      if (isFileDrag(e.dataTransfer.types)) e.preventDefault();
    },
    onDragLeave: () => {
      dragDepth.current = Math.max(0, dragDepth.current - 1);
      if (!dragDepth.current) setDragging(false);
    },
    onDrop: (e: DragEvent) => {
      dragDepth.current = 0;
      setDragging(false);
      if (handleDrop(e.dataTransfer, add, onError)) e.preventDefault();
    },
  };
  const onPaste = (e: ClipboardEvent) => handlePaste(e, add, onError);

  return { files, dragging, add, remove, clear, payload, dropProps, onPaste };
}

export function AttachList({ files, onRemove }: { files: PendingFile[]; onRemove: (id: string) => void }) {
  if (!files.length) return null;
  return (
    <div className="attach-list">
      {files.map((f) => (
        <div
          key={f.id}
          className={`attach-item${f.preview ? ' image' : ''}`}
          title={`${f.file.name} · ${formatSize(f.file.size)}`}
        >
          {f.preview ? (
            <img
              src={f.preview}
              alt={f.file.name}
            />
          ) : (
            <span className="attach-name">
              <Icon name="clip" /> {f.file.name}
            </span>
          )}
          <button
            type="button"
            className="attach-remove"
            onClick={() => onRemove(f.id)}
            title="Убрать"
            aria-label={`Убрать ${f.file.name}`}
          >
            <Icon name="x" />
          </button>
        </div>
      ))}
    </div>
  );
}

/** Кнопка «Приложить» со скрытым выбором файлов. */
export function AttachButton({ onFiles, disabled }: { onFiles: (files: FileList | null) => void; disabled?: boolean }) {
  const picker = useRef<HTMLInputElement>(null);
  return (
    <>
      <input
        ref={picker}
        type="file"
        multiple
        hidden
        onChange={(e) => {
          onFiles(e.target.files);
          e.target.value = '';
        }}
      />
      <button
        type="button"
        className="btn attach-btn"
        onClick={() => picker.current?.click()}
        disabled={disabled}
        title="Приложить файлы (до 25 МБ; можно вставить Ctrl+V или перетащить)"
      >
        <Icon name="clip" /> Приложить
      </button>
    </>
  );
}

export function DropHint() {
  return <div className="composer-drop">Отпустите, чтобы приложить</div>;
}
