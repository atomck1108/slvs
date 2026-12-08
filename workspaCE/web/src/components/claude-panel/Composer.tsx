import { memo, useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import type { ChatAttachment } from '../../../../shared/types.ts';
import { formatCost } from '../../format.ts';
import type { QuickAction } from '../../prompts.ts';
import { filesFromPaths, formatSize, handleDrop, handlePaste, readSystemClipboard, snapshotFiles, toPending, type PendingFile } from '../Attachments.tsx';
import { isFileDrag, parseUriList } from '../../attach.ts';
import { NativeField } from '../../nativeComposer.ts';
import { noteTyping } from '../../typing.ts';
import { Icon } from '../Icon.tsx';
import { ownerTyping } from '../../ownerTyping.ts';
import { useAgentName } from '../../agent.ts';
import { TOUCH } from './layout.ts';
import type { SendOptions } from './useSessionCommands.ts';

/** Текст в поле ввода снаружи: правка последнего сообщения (`replace`) или возврат неотправленного. */
export interface ComposerDraft {
  text: string;
  attachments: ChatAttachment[];
  /** Отправка заменит последнее сообщение с этим текстом (правка); нет — обычное новое сообщение. */
  replace?: string;
}

/** Стёрли часть текста — поле ужимается по тексту после такой паузы в стирании, мс. */
const SHRINK_MS = 400;

/** Композер под memo: стрим, события и таймеры панели его не трогают (пропсы стабильные). */
export const Composer = memo(function Composer({
  hasTask,
  actions,
  running,
  disabled,
  onSend,
  onInterrupt,
  onError,
  imageWarning,
  cost,
  spend,
  talk,
  draft,
  onDraftTaken,
  onEditLast,
}: {
  /** Положить в поле (правка последнего сообщения или возврат неотправленного); взяли — `onDraftTaken`. */
  draft?: ComposerDraft | null;
  onDraftTaken?: () => void;
  /** Стрелка вверх в пустом поле: открыть правку последнего сообщения; false — править нечего. */
  onEditLast?: () => boolean;
  /** Кнопка сборки у поля ввода (разговор голосом). */
  talk?: ReactNode;
  /** Текущая модель отказывалась от картинок: спросить перед отправкой. */
  imageWarning: string | null;
  hasTask: boolean;
  actions: QuickAction[];
  running: boolean;
  disabled: boolean;
  onSend: (text: string, withContext: boolean, files?: File[], opts?: SendOptions) => Promise<boolean>;
  onInterrupt: () => void;
  onError: (text: string) => void;
  cost: number;
  /** Расход BotHub/Cursor за сессию; есть — показывается вместо $. */
  spend?: string;
}) {
  const agent = useAgentName();
  // Поле ввода неуправляемое: текст живёт в DOM, React перерисовывает композер, только когда поле стало
  // пустым или непустым (кнопка «Отправить»). Нажатие не рендерит React и не раскладывает окно лишний раз.
  const [hasText, setHasText] = useState(false);
  // Черновик есть — владелец печатает (`ownerTyping.ts`; нативное поле нажатий странице не шлёт).
  useEffect(() => ownerTyping.draft(hasText), [hasText]);
  const [files, setFiles] = useState<PendingFile[]>([]);
  // Превью картинок (object URL) держат файл в памяти — отпускаем их, когда композер уходит (смена сессии).
  const filesRef = useRef(files);
  filesRef.current = files;
  useEffect(
    () => () => {
      for (const f of filesRef.current) if (f.preview) URL.revokeObjectURL(f.preview);
    },
    [],
  );
  // Вложения прежнего сообщения при правке (уже на сервере) и текст сообщения, которое отправка заменит.
  const [kept, setKept] = useState<ChatAttachment[]>([]);
  const keptRef = useRef(kept);
  keptRef.current = kept;
  const [editing, setEditing] = useState<string | null>(null);
  const editingRef = useRef(editing);
  editingRef.current = editing;
  const [dragging, setDragging] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);

  const addFiles = async (list: FileList | File[] | null | undefined) => {
    const incoming = await snapshotFiles(list, onError);
    if (incoming.length) setFiles((prev) => [...prev, ...incoming.map(toPending)]);
  };
  const removeFile = (id: string) =>
    setFiles((prev) => {
      const f = prev.find((x) => x.id === id);
      if (f?.preview) URL.revokeObjectURL(f.preview);
      return prev.filter((x) => x.id !== id);
    });

  // Файлы принимает вся панель чата (.chat-panel) — лента, шапка, поле, — а не только поле ввода: в
  // своей панели, даже когда рядом открыт второй чат. Пока файл над панелью — рамка на всю панель.
  const root = useRef<HTMLDivElement>(null);
  const addRef = useRef(addFiles);
  addRef.current = addFiles;
  const errRef = useRef(onError);
  errRef.current = onError;
  useEffect(() => {
    const panel = root.current?.closest<HTMLElement>('.chat-panel') ?? root.current;
    if (!panel) return;
    let depth = 0;
    const show = (on: boolean) => {
      setDragging(on);
      panel.classList.toggle('file-drop', on);
    };
    const enter = (e: DragEvent) => {
      if (!e.dataTransfer || !isFileDrag(e.dataTransfer.types)) return;
      e.preventDefault();
      depth++;
      show(true);
    };
    const over = (e: DragEvent) => {
      if (!e.dataTransfer || !isFileDrag(e.dataTransfer.types)) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = 'copy';
    };
    const leave = () => {
      depth = Math.max(0, depth - 1);
      if (!depth) show(false);
    };
    const drop = (e: DragEvent) => {
      depth = 0;
      show(false);
      // Форма с вложениями внутри панели уже взяла файлы.
      if (!e.dataTransfer || !isFileDrag(e.dataTransfer.types) || e.defaultPrevented) return;
      // Файлы или ссылки file:// (Dolphin в WebKitGTK отдаёт и так) — к сообщению.
      handleDrop(e.dataTransfer, (files) => addRef.current(files), (text) => errRef.current(text));
      e.preventDefault();
    };
    panel.addEventListener('dragenter', enter);
    panel.addEventListener('dragover', over);
    panel.addEventListener('dragleave', leave);
    panel.addEventListener('drop', drop);
    return () => {
      panel.removeEventListener('dragenter', enter);
      panel.removeEventListener('dragover', over);
      panel.removeEventListener('dragleave', leave);
      panel.removeEventListener('drop', drop);
      panel.classList.remove('file-drop');
    };
  }, []);

  // Нативное поле окна S.L.V.S. (desk-app, `nativeComposer.ts`): текст набирается в виджете GTK поверх
  // поля страницы, которое остаётся местом под него. Нет окна (браузер, телефон) — обычное поле страницы.
  const native = useRef<NativeField | null>(null);
  const [nativeOn, setNativeOn] = useState(false);

  // Высота поля по тексту — раз в кадр, сколько бы нажатий в него ни пришлось. Пока текст растёт,
  // хватает одного чтения scrollHeight. Сброс на auto (вторая раскладка всего поля) на каждом Backspace
  // стоил ~7 мс нажатия, а под нагрузкой — секунды отставания и потерянные Backspace: поле ужимается
  // после паузы в стирании (SHRINK_MS) или сразу, когда опустело.
  const lastLen = useRef(0);
  const sizeFrame = useRef(0);
  const shrinkTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const fitHeight = useCallback((shrink = false) => {
    sizeFrame.current = 0;
    const el = area.current;
    if (!el || native.current) return;
    const len = el.value.length;
    const shrunk = len < lastLen.current;
    lastLen.current = len;
    if (!len || shrink) el.style.height = 'auto';
    else if (shrunk) {
      if (shrinkTimer.current) clearTimeout(shrinkTimer.current);
      shrinkTimer.current = setTimeout(() => {
        shrinkTimer.current = null;
        fitHeight(true);
      }, SHRINK_MS);
      return;
    } else if (el.scrollHeight <= el.clientHeight) return;
    el.style.height = `${Math.min(el.scrollHeight, 220)}px`;
  }, []);
  const scheduleFit = useCallback(() => {
    if (!sizeFrame.current) sizeFrame.current = requestAnimationFrame(() => fitHeight());
  }, [fitHeight]);
  useEffect(
    () => () => {
      cancelAnimationFrame(sizeFrame.current);
      if (shrinkTimer.current) clearTimeout(shrinkTimer.current);
    },
    [],
  );
  const setValue = (value: string) => {
    const el = area.current;
    if (native.current) native.current.setText(value);
    else if (el) el.value = value;
    setHasText(value.trim().length > 0);
    scheduleFit();
  };

  const focusField = () => {
    if (native.current) native.current.focus();
    else {
      const el = area.current;
      el?.focus();
      el?.setSelectionRange(el.value.length, el.value.length);
    }
  };
  // Правка последнего сообщения или возврат неотправленного: текст и вложения — в поле, фокус туда.
  useEffect(() => {
    if (!draft) return;
    onDraftTaken?.();
    setValue(draft.text);
    setKept(draft.attachments);
    setEditing(draft.replace ?? null);
    focusField();
  }, [draft]); // eslint-disable-line react-hooks/exhaustive-deps
  /** Отменить правку: поле пустое, прежнее сообщение остаётся как было. */
  const cancelEdit = () => {
    setValue('');
    setKept([]);
    setEditing(null);
  };
  /** Стрелка вверх / Escape в поле; true — обработано здесь. */
  const fieldKey = (key: 'Escape' | 'ArrowUp'): boolean => {
    if (key === 'Escape') {
      if (editingRef.current === null) return false;
      cancelEdit();
      return true;
    }
    if (editingRef.current !== null || filesRef.current.length || keptRef.current.length) return false;
    return onEditLast?.() ?? false;
  };

  const canSend = (hasText || files.length > 0 || kept.length > 0) && !disabled;
  const [warnImages, setWarnImages] = useState(false);
  const hasImages = files.some((f) => f.file.type.startsWith('image/'));
  useEffect(() => {
    if (!hasImages) setWarnImages(false);
  }, [hasImages]);
  /** Отправка. `given` — текст, который нативное поле уже отдало по Enter (и само очистилось). */
  const submit = async (force = false, given?: string) => {
    ownerTyping.sent();
    const field = native.current;
    const sending = filesRef.current;
    const keep = keptRef.current;
    const replace = editingRef.current ?? undefined;
    const back = (text: string) => {
      if (text && field) field.restore(text);
    };
    if (given !== undefined ? disabled || (!given.trim() && !sending.length && !keep.length) : !canSend) {
      back(given ?? '');
      return;
    }
    if (!force && imageWarning && sending.some((f) => f.file.type.startsWith('image/'))) {
      setWarnImages(true);
      back(given ?? '');
      return;
    }
    setWarnImages(false);
    const value = (given ?? (field ? await field.take() : (area.current?.value ?? ''))).trim();
    if (field) setHasText(false);
    else setValue('');
    setFiles([]);
    setKept([]);
    setEditing(null);
    // Состояние задачи сервер прикладывает сам — только когда оно изменилось с прошлого раза.
    void onSend(value, hasTask, sending.map((f) => f.file), { keep, replace }).then((ok) => {
      if (!ok) {
        // Не ушло — возвращаем текст и файлы, чтобы не потерять.
        if (field) field.restore(value);
        else if (!area.current?.value) setValue(value);
        setFiles((prev) => (prev.length ? prev : sending));
        setKept((prev) => (prev.length ? prev : keep));
        setEditing((prev) => prev ?? replace ?? null);
      } else {
        for (const f of sending) if (f.preview) URL.revokeObjectURL(f.preview);
      }
    });
  };

  // События нативного поля — через ref: обработчик видит текущие файлы, флаги и колбэки.
  const nativeEvents = useRef({ submit, addFiles, onError, fieldKey });
  nativeEvents.current = { submit, addFiles, onError, fieldKey };
  useEffect(() => {
    const el = area.current;
    if (!el) return;
    let dead = false;
    void NativeField.open(el, {
      empty: (empty) => setHasText(!empty),
      submit: (text) => void nativeEvents.current.submit(false, text),
      paste: () => {
        const { addFiles: add, onError: fail } = nativeEvents.current;
        void readSystemClipboard()
          .then(({ files: got, text }) => {
            if (got.length) return add(got);
            if (text) native.current?.insert(text);
            else fail('В системном буфере нет картинки или файла');
          })
          .catch((e: unknown) => fail(e instanceof Error ? e.message : String(e)));
      },
      drop: (uris) => {
        const { addFiles: add, onError: fail } = nativeEvents.current;
        void filesFromPaths(parseUriList(uris))
          .then((got) => add(got))
          .catch((e: unknown) => fail(`Не приложить: ${e instanceof Error ? e.message : String(e)}`));
      },
      key: (key) => nativeEvents.current.fieldKey(key),
    }).then((f) => {
      if (!f) return;
      if (dead) {
        f.close();
        return;
      }
      native.current = f;
      // Текст, положенный до открытия нативного поля (правка, возврат неотправленного), — туда.
      if (el.value) f.setText(el.value);
      el.value = '';
      el.style.height = '';
      setNativeOn(true);
    });
    return () => {
      dead = true;
      native.current?.close();
      native.current = null;
    };
  }, []);
  useEffect(() => {
    native.current?.setFlags(disabled, files.length > 0);
  }, [nativeOn, disabled, files.length]);

  return (
    <div
      ref={root}
      className={`composer${dragging ? ' dragging' : ''}`}
    >
      {actions.length > 0 && (
        <div className="qa-chips">
          {actions.map((a) => (
            <button
              key={a.key}
              className="chip action"
              title={a.hint}
              disabled={disabled}
              onClick={() => {
                void onSend(a.text, hasTask);
              }}
            >
              {a.label}
            </button>
          ))}
        </div>
      )}
      {editing !== null && (
        <div className="composer-edit">
          <Icon name="edit" />
          <span>Правка последнего сообщения: отправка заменит его, ответ на него тоже уберётся</span>
          <button
            className="link-btn"
            onClick={cancelEdit}
            title="Отменить правку (Esc): сообщение останется как было"
          >
            отменить
          </button>
        </div>
      )}
      {files.length + kept.length > 0 && (
        <div className="attach-list">
          {kept.map((a) => (
            <div
              key={a.url}
              className={`attach-item${a.image ? ' image' : ''}`}
              title={`${a.name} · из прежнего сообщения`}
            >
              {a.image ? (
                <img
                  src={a.url}
                  alt={a.name}
                />
              ) : (
                <span className="attach-name">
                  <Icon name="clip" /> {a.name}
                </span>
              )}
              <button
                className="attach-remove"
                onClick={() => setKept((prev) => prev.filter((x) => x.url !== a.url))}
                title="Убрать"
                aria-label={`Убрать ${a.name}`}
              >
                <Icon name="x" />
              </button>
            </div>
          ))}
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
                className="attach-remove"
                onClick={() => removeFile(f.id)}
                title="Убрать"
                aria-label={`Убрать ${f.file.name}`}
              >
                <Icon name="x" />
              </button>
            </div>
          ))}
        </div>
      )}
      {warnImages && imageWarning && (
        <div className="composer-warn">
          <span>{imageWarning} Отправить без картинок или сменить модель (выбор модели выше)?</span>
          <button
            className="btn small"
            onClick={() => {
              setFiles((prev) => {
                for (const f of prev) if (f.preview && f.file.type.startsWith('image/')) URL.revokeObjectURL(f.preview);
                return prev.filter((f) => !f.file.type.startsWith('image/'));
              });
              setWarnImages(false);
            }}
          >
            Убрать картинки
          </button>
          <button
            className="btn small"
            onClick={() => void submit(true)}
          >
            Всё равно отправить
          </button>
        </div>
      )}
      <div className="composer-box">
        <input
          ref={picker}
          type="file"
          multiple
          hidden
          onChange={(e) => {
            void addFiles(e.target.files);
            e.target.value = '';
          }}
        />
        <button
          className="send-btn attach"
          onClick={() => picker.current?.click()}
          disabled={disabled}
          title="Приложить файлы или картинки (можно вставить Ctrl+V или перетащить)"
          aria-label="Приложить файлы"
        >
          <Icon name="clip" />
        </button>
        <button
          className="send-btn attach paste-btn"
          onClick={() =>
            void readSystemClipboard()
              .then(({ files }) => (files.length ? addFiles(files) : onError('В системном буфере нет картинки или файла')))
              .catch((e: unknown) => onError(e instanceof Error ? e.message : String(e)))
          }
          disabled={disabled}
          title="Вставить картинку или файлы из системного буфера (если Ctrl+V их не вставил)"
          aria-label="Вставить из буфера обмена"
        >
          <Icon name="copy" />
        </button>
        <textarea
          ref={area}
          defaultValue=""
          rows={1}
          className={nativeOn ? 'native-under' : undefined}
          readOnly={nativeOn}
          tabIndex={nativeOn ? -1 : undefined}
          onFocus={nativeOn ? () => native.current?.focus() : undefined}
          placeholder={hasTask ? 'Что сделать по задаче?' : `Спросите ${agent}…`}
          onChange={(e) => {
            noteTyping();
            const filled = e.target.value.trim().length > 0;
            if (filled !== hasText) setHasText(filled);
            scheduleFit();
          }}
          onPaste={(e) => handlePaste(e, addFiles, onError)}
          onKeyDown={(e) => {
            noteTyping();
            // Стрелка вверх в пустом поле — правка последнего сообщения (как история в терминале);
            // Escape — отмена правки. В непустом поле стрелка двигает курсор, как обычно.
            const plain = !e.shiftKey && !e.altKey && !e.ctrlKey && !e.metaKey && !e.nativeEvent.isComposing;
            if (plain && ((e.key === 'ArrowUp' && !e.currentTarget.value) || e.key === 'Escape') && fieldKey(e.key)) {
              e.preventDefault();
              e.stopPropagation();
              return;
            }
            // Enter — отправить, Shift+Enter — новая строка. На сенсорной клавиатуре Shift нет:
            // там Enter переносит строку, отправка — кнопкой.
            if (e.key !== 'Enter' || e.shiftKey || e.altKey || e.nativeEvent.isComposing) return;
            if (e.ctrlKey || e.metaKey || !TOUCH.matches) {
              e.preventDefault();
              void submit();
            }
          }}
        />
        {talk}
        {running ? (
          <button
            className="send-btn stop"
            onClick={onInterrupt}
            title="Остановить"
          >
            <Icon name="stop" />
          </button>
        ) : null}
        <button
          className="send-btn"
          onClick={() => void submit()}
          disabled={!canSend}
          title="Отправить (Enter)"
        >
          <Icon name="send" />
        </button>
      </div>
      <div className="composer-foot">
        <span />
        <span
          className="muted small nowrap"
          title={'Shift+Enter — перенос строки\nCtrl+W — расширить выделение (слово → путь → кавычки → скобки → строка → абзац → всё)\nCtrl+Shift+W — сузить обратно'}
        >
          <span className="hide-touch">Enter — отправить · Shift+Enter — перенос</span>
          {spend || cost > 0 ? <span className="hide-touch"> · </span> : null}
          {spend ? spend : cost > 0 ? formatCost(cost) : ''}
        </span>
      </div>
    </div>
  );
});
