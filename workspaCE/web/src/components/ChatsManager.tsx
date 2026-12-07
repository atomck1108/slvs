import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import type { ChatInfo, ChatItem, ChatRemoval } from '../../../shared/types.ts';
import { ChatItemView, DaySeparator, SubagentCard } from './ChatItems.tsx';
import { api, errorText, useApi, useLocalStorage } from '../api.ts';
import { formatFullTime, formatTime } from '../format.ts';
import { withDaySeparators } from '../chatTime.ts';
import { groupChat } from '../toolBrief.ts';
import { formatSize } from './Attachments.tsx';
import { Icon } from './Icon.tsx';
import { useDesk } from '../desk.ts';

/** Ответ на разрешение в окне чтения не нужен: чат закрыт. */
const noAnswer = async () => {};

/** Что удалить: один чат, выбранные или по фильтру (пустые, старше N дней). */
export type ChatDeleteRequest =
  | { kind: 'one'; id: string; title: string }
  | { kind: 'many'; ids: string[] }
  | { kind: 'filter'; project: string; emptyOnly?: boolean; olderThanDays?: number; label: string };

const FILE_HINT =
  'Без галочки удаляется только запись в списке S.L.V.S. — разговор можно продолжить в терминале: claude --resume. ' +
  'С галочкой через 10 секунд удаляется и транскрипт ~/.claude/projects/…/<id>.jsonl (с субагентами) — навсегда.';

function requestText(r: ChatDeleteRequest): string {
  if (r.kind === 'one') return `Удалить чат «${r.title || 'без названия'}»?`;
  if (r.kind === 'many') return `Удалить выбранные чаты (${r.ids.length})?`;
  return `Удалить ${r.label}?`;
}

async function perform(r: ChatDeleteRequest, files: boolean): Promise<ChatRemoval> {
  if (r.kind === 'one')
    return api<ChatRemoval>(`/api/claude/sessions/stored/${encodeURIComponent(r.id)}${files ? '?files=1' : ''}`, { method: 'DELETE' });
  const body =
    r.kind === 'many'
      ? { ids: r.ids, files }
      : { project: r.project, emptyOnly: r.emptyOnly || undefined, olderThanDays: r.olderThanDays, files };
  return api<ChatRemoval>('/api/claude/sessions/stored/cleanup', { json: body });
}

/**
 * Удаление чатов с подтверждением и «Отменить»: `ask` открывает диалог; `dialog` и `toast` — что нарисовать.
 * `onChanged` — список чатов поменялся (удалили или вернули); `removed` — id удалённых.
 */
export function useChatDelete(
  onChanged: (removed: string[]) => void,
  notify: (text: string, tone?: 'info' | 'ok' | 'error') => void,
  /** Удалить не дали, потому что это чат куратора: вместо тупика — предложить починку. */
  onCuratorRefused?: () => void,
) {
  const [request, setRequest] = useState<ChatDeleteRequest | null>(null);
  const [toast, setToast] = useState<{ removal: ChatRemoval; until: number } | null>(null);
  const changed = useRef(onChanged);
  changed.current = onChanged;

  const confirm = async (files: boolean) => {
    if (!request) return;
    const r = request;
    setRequest(null);
    try {
      const removal = await perform(r, files);
      changed.current(removal.removed.map((s) => s.sdkSessionId));
      if (removal.removed.length === 0) {
        notify(removal.skipped.length ? `Ничего не удалено: ${removal.skipped.map((s) => s.reason).join('; ')}` : 'Под условие не попал ни один чат', 'info');
        return;
      }
      setToast({ removal, until: Date.now() + removal.undoMs });
    } catch (e) {
      const text = errorText(e);
      if (onCuratorRefused && text.includes('чат куратора')) onCuratorRefused();
      else notify(text, 'error');
    }
  };

  const undo = async () => {
    const token = toast?.removal.undoToken;
    setToast(null);
    if (!token) return;
    try {
      await api('/api/claude/sessions/stored/undo', { json: { token } });
      changed.current([]);
      notify('Чаты возвращены', 'ok');
    } catch (e) {
      notify(errorText(e), 'error');
    }
  };

  const dialog = request && (
    <DeleteChatDialog
      text={requestText(request)}
      onConfirm={(files) => void confirm(files)}
      onClose={() => setRequest(null)}
    />
  );
  // Тост отдельно: при открытом менеджере его надо рисовать внутри модального диалога,
  // иначе он под «инертным» фоном и «Отменить» не нажать.
  const toastEl = toast && (
    <UndoToast
      removal={toast.removal}
      until={toast.until}
      onUndo={() => void undo()}
      onDone={() => setToast(null)}
    />
  );
  /** Удалили не через диалог (например, «Очистить историю» с «удалить совсем»): тост «Отменить». */
  const show = (removal: ChatRemoval) => {
    if (removal.removed.length) setToast({ removal, until: Date.now() + removal.undoMs });
  };
  return { ask: setRequest, show, dialog, toast: toastEl };
}

function DeleteChatDialog({ text, onConfirm, onClose }: { text: string; onConfirm: (files: boolean) => void; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [files, setFiles] = useState(false);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  return (
    <dialog
      ref={dialog}
      className="dialog chat-delete-dialog"
      onClose={onClose}
    >
      <h2>{text}</h2>
      <label className="inline-check">
        <input
          type="checkbox"
          checked={files}
          onChange={(e) => setFiles(e.target.checked)}
        />{' '}
        удалить и файл разговора Claude Code
      </label>
      <p className="muted small">
        {FILE_HINT} Куратора и чаты незакрытых задач доски удалить нельзя.
      </p>
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          Отмена
        </button>
        <button
          className="btn danger"
          onClick={() => onConfirm(files)}
        >
          Удалить
        </button>
      </div>
    </dialog>
  );
}

function UndoToast({ removal, until, onUndo, onDone }: { removal: ChatRemoval; until: number; onUndo: () => void; onDone: () => void }) {
  const [left, setLeft] = useState(Math.max(0, until - Date.now()));
  const done = useRef(onDone);
  done.current = onDone;
  useEffect(() => {
    const t = setInterval(() => {
      const l = until - Date.now();
      if (l <= 0) done.current();
      else setLeft(l);
    }, 250);
    return () => clearInterval(t);
  }, [until]);
  const n = removal.removed.length;
  const what = n === 1 ? `Чат «${removal.removed[0]?.title ?? ''}» удалён` : `Удалено чатов: ${n}`;
  return (
    <div
      className="undo-toast"
      role="status"
    >
      <span className="ellipsis">
        {what}
        {removal.files ? ' вместе с файлами Claude Code' : ''}
        {removal.skipped.length ? ` · пропущено ${removal.skipped.length}` : ''}
      </span>
      <button
        className="btn small"
        onClick={onUndo}
      >
        Отменить · {Math.ceil(left / 1000)}
      </button>
    </div>
  );
}

/**
 * «Чаты» (раздел настроек): все сохранённые чаты проекта — заголовок, дата, ходы, размер; открыть,
 * прочитать, удалить. В панели Claude выбора чатов нет: там чат места — куратор или чат задачи.
 */
export function ChatsManager({
  projectId,
  tick,
  onDelete,
  onAdopt,
  onOpen,
}: {
  /** Проект со своей доской: «Сделать куратором» старый чат проекта. */
  onAdopt?: (sdkSessionId: string) => void;
  /** Открыть чат в панели справа (продолжить разговор). `false` — продолжить нельзя: читалка. */
  onOpen: (chat: ChatInfo) => Promise<boolean>;
  projectId: string;
  /** Растёт после удаления и отмены: перечитать список. */
  tick: number;
  onDelete: (r: ChatDeleteRequest) => void;
}) {
  const chats = useApi<ChatInfo[]>(`/api/claude/sessions/stored?project=${encodeURIComponent(projectId)}`, tick);
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [reading, setReading] = useState<ChatInfo | null>(null);
  const list = useMemo(() => chats.data ?? [], [chats.data]);
  // Удалённые снимаются с выбора.
  useEffect(() => {
    setChecked((c) => new Set([...c].filter((id) => list.some((x) => x.sdkSessionId === id))));
  }, [list]);
  const selectable = list.filter((c) => !c.locked);
  const toggle = (id: string) =>
    setChecked((c) => {
      const n = new Set(c);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });
  const allOn = selectable.length > 0 && selectable.every((c) => checked.has(c.sdkSessionId));
  const emptyCount = selectable.filter((c) => c.empty && !c.live).length;
  const cutoff = Date.now() - 30 * 86_400_000;
  const oldCount = selectable.filter((c) => !c.live && Date.parse(c.lastActiveAt) < cutoff).length;
  const totalSize = list.reduce((s, c) => s + c.size, 0);

  return (
    <div className="chats-section">
      <div className="muted small">
        {chats.data ? `${list.length} чатов · файлы Claude Code ${formatSize(totalSize)}` : chats.error ?? 'Загрузка…'}
      </div>
      <div className="chats-actions">
        <button
          className="btn small"
          disabled={emptyCount === 0}
          onClick={() => onDelete({ kind: 'filter', project: projectId, emptyOnly: true, label: `пустые чаты (${emptyCount})` })}
          title="Нет сообщений или меньше двух ходов"
        >
          Удалить пустые · {emptyCount}
        </button>
        <button
          className="btn small"
          disabled={oldCount === 0}
          onClick={() => onDelete({ kind: 'filter', project: projectId, olderThanDays: 30, label: `чаты старше 30 дней (${oldCount})` })}
        >
          Старше 30 дней · {oldCount}
        </button>
        <span className="grow" />
        <button
          className="btn small danger"
          disabled={checked.size === 0}
          onClick={() => onDelete({ kind: 'many', ids: [...checked] })}
        >
          <Icon name="trash" /> Удалить выбранные · {checked.size}
        </button>
      </div>
      <div className="chats-table">
        <label className="chats-row chats-head">
          <input
            type="checkbox"
            checked={allOn}
            disabled={selectable.length === 0}
            onChange={() => setChecked(allOn ? new Set() : new Set(selectable.map((c) => c.sdkSessionId)))}
            aria-label="Выбрать все"
          />
          <span className="grow">Чат</span>
          <span className="chats-num">Ходы</span>
          <span className="chats-num">Размер</span>
          <span className="chats-date">Когда</span>
          <span className="chats-trash" />
        </label>
        {list.map((c) => (
          <label
            key={c.sdkSessionId}
            className={`chats-row${c.locked ? ' locked' : ''}`}
            title={c.locked ?? `${c.sdkSessionId}\nСоздан ${formatFullTime(c.createdAt)}\nПоследняя активность ${formatFullTime(c.lastActiveAt)}`}
          >
            <input
              type="checkbox"
              checked={checked.has(c.sdkSessionId)}
              disabled={Boolean(c.locked)}
              onChange={() => toggle(c.sdkSessionId)}
            />
            <span className="grow chats-title">
              <span className="ellipsis">{c.title || 'без названия'}</span>
              <span className="chats-tags">
                {c.taskKey && <span className="chip">{c.taskKey}</span>}
                {c.live && <span className="chip ok">открыт</span>}
                {c.empty && <span className="chip">пустой</span>}
                {!c.transcript && <span className="chip">нет файла</span>}
                {c.locked && <span className="chip warn">защищён</span>}
              </span>
            </span>
            <span className="chats-num">{c.turns}</span>
            <span className="chats-num">{c.size ? formatSize(c.size) : '—'}</span>
            <span className="chats-date">{formatTime(c.lastActiveAt)}</span>
            <button
              className="btn small ghost"
              onClick={(e) => {
                e.preventDefault();
                void onOpen(c).then((ok) => {
                  if (!ok && c.transcript) setReading(c);
                });
              }}
              title="Открыть этот чат в панели справа"
            >
              Открыть
            </button>
            {c.transcript && (
              <button
                className="icon-btn"
                onClick={(e) => {
                  e.preventDefault();
                  setReading(c);
                }}
                title="Прочитать (без запуска Claude)"
                aria-label="Прочитать чат"
              >
                <Icon name="note" />
              </button>
            )}
            {onAdopt && c.canAdopt && (
              <button
                className="btn small ghost"
                onClick={(e) => {
                  e.preventDefault();
                  if (confirm(`Сделать чат «${c.title || 'без названия'}» куратором проекта? Нынешний куратор уйдёт в старые чаты.`)) onAdopt(c.sdkSessionId);
                }}
                title="Сделать этот чат куратором проекта (нынешний — в старые чаты)"
              >
                куратором
              </button>
            )}
            <button
              className="icon-btn chats-trash"
              disabled={Boolean(c.locked)}
              onClick={(e) => {
                e.preventDefault();
                onDelete({ kind: 'one', id: c.sdkSessionId, title: c.title });
              }}
              title={c.locked ?? 'Удалить этот чат'}
              aria-label="Удалить чат"
            >
              <Icon name="trash" />
            </button>
          </label>
        ))}
        {chats.data && list.length === 0 && <div className="empty-small">Сохранённых чатов нет.</div>}
      </div>
      <p className="muted small">{FILE_HINT}</p>
      {reading && (
        <ChatReader
          chat={reading}
          onClose={() => setReading(null)}
        />
      )}
    </div>
  );
}

/** Прочитать старый чат без запуска процесса: хвост ленты из транскрипта. `actions` — кнопки перед «Закрыть». */
export function ChatReader({
  chat,
  onClose,
  actions,
  onCurator,
}: {
  chat: Pick<ChatInfo, 'sdkSessionId' | 'title' | 'lastActiveAt'> & { turns?: number };
  onClose: () => void;
  actions?: (close: () => void) => ReactNode;
  /** Чат завершённой задачи: переход к куратору проекта одним нажатием. */
  onCurator?: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const items = useApi<{ items: ChatItem[]; older: number }>(`/api/claude/sessions/stored/${encodeURIComponent(chat.sdkSessionId)}/items?limit=300`);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  return (
    <dialog
      ref={dialog}
      className="dialog chat-reader"
      onClose={onClose}
    >
      <h2 className="ellipsis">{chat.title || 'без названия'}</h2>
      <div className="muted small">
        <span title={formatFullTime(chat.lastActiveAt)}>{formatTime(chat.lastActiveAt)}</span>
        {chat.turns !== undefined ? ` · ходов ${chat.turns}` : ''}
        {items.data?.older ? ` · раньше ещё ${items.data.older}` : ''}
      </div>
      <div className="chat-reader-log">
        {items.error && <div className="banner error">{items.error}</div>}
        {!items.data && !items.error && <div className="muted small">Загрузка…</div>}
        {/* Каждый элемент отдельно, субагенты — карточками со своей лентой. */}
        {withDaySeparators(groupChat(items.data?.items ?? [], true)).map((unit) =>
          unit.kind === 'day' ? (
            <DaySeparator
              key={unit.id}
              label={unit.label}
              ts={unit.ts}
            />
          ) : unit.kind === 'subagent' ? (
            <SubagentCard
              key={unit.id}
              unit={unit}
              answer={noAnswer}
            />
          ) : unit.kind === 'item' ? (
          <ChatItemView
            key={unit.item.id}
            item={unit.item}
            answer={noAnswer}
            ended
          />
          ) : null,
        )}
        {items.data && items.data.items.length === 0 && <div className="empty-small">В транскрипте нет сообщений.</div>}
      </div>
      <div className="dialog-actions">
        {onCurator && (
          <button
            className="btn"
            onClick={onCurator}
            title="Открыть чат куратора проекта"
          >
            ★ Куратор
          </button>
        )}
        {actions?.(() => dialog.current?.close())}
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          Закрыть
        </button>
      </div>
    </dialog>
  );
}

/** Раздел настроек «Чаты»: все чаты выбранного проекта — открыть в панели, прочитать, удалить. */
export function ChatsSettings({ projects }: { projects: { id: string; name: string }[] }) {
  const { notify, openStoredChat } = useDesk();
  // Проект раздела — свой выбор (помнится), иначе последний открытый проект, иначе первый.
  const [chosen, setChosen] = useLocalStorage<string | null>('desk.chatsProject', null);
  const [last] = useState(() => {
    try {
      return localStorage.getItem('desk.lastProject');
    } catch {
      return null;
    }
  });
  const projectId = [chosen, last].map((id) => projects.find((p) => p.id === id)?.id).find(Boolean) ?? projects[0]?.id ?? '';
  const setProjectId = (id: string) => setChosen(id);
  const [tick, setTick] = useState(0);
  const chatDelete = useChatDelete(() => setTick((t) => t + 1), notify);
  return (
    <section className="card">
      <div className="chats-settings-head">
        <h2>Чаты</h2>
        <select
          className="select small"
          value={projectId}
          onChange={(e) => setProjectId(e.target.value)}
          aria-label="Проект"
        >
          {projects.map((p) => (
            <option
              key={p.id}
              value={p.id}
            >
              {p.name}
            </option>
          ))}
        </select>
      </div>
      <p className="muted small">
        Все чаты проекта. В панели Claude чат выбирает место: на странице задачи и по кнопке «Чат» — чат этой задачи, в остальных местах — куратор
        проекта. Отсюда можно открыть любой чат.
      </p>
      {projectId && (
        <ChatsManager
          key={projectId}
          projectId={projectId}
          tick={tick}
          onDelete={chatDelete.ask}
          onOpen={(c) => openStoredChat(projectId, c.taskKey ?? null, c.sdkSessionId)}
          onAdopt={(sdk) =>
            void api(`/api/p/${encodeURIComponent(projectId)}/board/curator/adopt`, { json: { sdk } })
              .then(() => {
                setTick((t) => t + 1);
                notify('Этот чат теперь куратор; прежний — в старых чатах', 'ok');
              })
              .catch((e: unknown) => notify(errorText(e), 'error'))
          }
        />
      )}
      {chatDelete.dialog}
      {chatDelete.toast}
    </section>
  );
}
