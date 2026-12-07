import { memo, useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { formatCost } from '../../format.ts';
import type { QuickAction } from '../../prompts.ts';
import { filesFromPaths, formatSize, handleDrop, handlePaste, readSystemClipboard, setPanelDropTarget, snapshotFiles, toPending, type PendingFile } from '../Attachments.tsx';
import { isFileDrag, parseUriList } from '../../attach.ts';
import { NativeField } from '../../nativeComposer.ts';
import { noteTyping } from '../../typing.ts';
import { Icon } from '../Icon.tsx';
import { ownerInput } from '../../companion/useInitiative.ts';
import { useAgentName } from '../../agent.ts';
import { TOUCH } from './layout.ts';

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
}: {
  /** Кнопка разговора голосом (компаньон включён и разговор включён на устройстве). */
  talk?: ReactNode;
  /** Текущая модель отказывалась от картинок: спросить перед отправкой. */
  imageWarning: string | null;
  hasTask: boolean;
  actions: QuickAction[];
  running: boolean;
  disabled: boolean;
  onSend: (text: string, withContext: boolean, files?: File[]) => Promise<boolean>;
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
  // Черновик есть — владелец печатает: инициатива компаньона молчит (нативное поле нажатий странице не шлёт).
  useEffect(() => ownerInput.draft(hasText), [hasText]);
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
  const [dragging, setDragging] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const dragDepth = useRef(0);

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

  // Файлы, брошенные на ленту или шапку панели мимо поля, — тоже сюда (`installDropGuard`).
  const addRef = useRef(addFiles);
  addRef.current = addFiles;
  useEffect(() => {
    const target = (files: File[]) => void addRef.current(files);
    setPanelDropTarget(target);
    return () => setPanelDropTarget(null);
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

  const canSend = (hasText || files.length > 0) && !disabled;
  const [warnImages, setWarnImages] = useState(false);
  const hasImages = files.some((f) => f.file.type.startsWith('image/'));
  useEffect(() => {
    if (!hasImages) setWarnImages(false);
  }, [hasImages]);
  /** Отправка. `given` — текст, который нативное поле уже отдало по Enter (и само очистилось). */
  const submit = async (force = false, given?: string) => {
    ownerInput.sent();
    const field = native.current;
    const sending = filesRef.current;
    const back = (text: string) => {
      if (text && field) field.restore(text);
    };
    if (given !== undefined ? disabled || (!given.trim() && !sending.length) : !canSend) {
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
    // Состояние задачи сервер прикладывает сам — только когда оно изменилось с прошлого раза.
    void onSend(value, hasTask, sending.map((f) => f.file)).then((ok) => {
      if (!ok) {
        // Не ушло — возвращаем текст и файлы, чтобы не потерять.
        if (field) field.restore(value);
        else if (!area.current?.value) setValue(value);
        setFiles((prev) => (prev.length ? prev : sending));
      } else {
        for (const f of sending) if (f.preview) URL.revokeObjectURL(f.preview);
      }
    });
  };

  // События нативного поля — через ref: обработчик видит текущие файлы, флаги и колбэки.
  const nativeEvents = useRef({ submit, addFiles, onError });
  nativeEvents.current = { submit, addFiles, onError };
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
    }).then((f) => {
      if (!f) return;
      if (dead) {
        f.close();
        return;
      }
      native.current = f;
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
      className={`composer${dragging ? ' dragging' : ''}`}
      onDragEnter={(e) => {
        if (!isFileDrag(e.dataTransfer.types)) return;
        e.preventDefault();
        dragDepth.current++;
        setDragging(true);
      }}
      onDragOver={(e) => {
        if (isFileDrag(e.dataTransfer.types)) e.preventDefault();
      }}
      onDragLeave={() => {
        dragDepth.current = Math.max(0, dragDepth.current - 1);
        if (!dragDepth.current) setDragging(false);
      }}
      onDrop={(e) => {
        dragDepth.current = 0;
        setDragging(false);
        // Файлы или ссылки file:// (Dolphin в WebKitGTK отдаёт и так) — к сообщению.
        if (handleDrop(e.dataTransfer, addFiles, onError)) e.preventDefault();
      }}
    >
      {dragging && <div className="composer-drop">Отпустите, чтобы приложить</div>}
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
      {files.length > 0 && (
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
