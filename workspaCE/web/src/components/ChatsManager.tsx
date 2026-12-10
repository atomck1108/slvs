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
import { t, useLang } from '../i18n/index.ts';

/** Ответ на разрешение в окне чтения не нужен: чат закрыт. */
const noAnswer = async () => {};

/** Что удалить: один чат, выбранные или по фильтру (пустые, старше N дней). */
export type ChatDeleteRequest =
  | { kind: 'one'; id: string; title: string }
  | { kind: 'many'; ids: string[] }
  | { kind: 'filter'; project: string; emptyOnly?: boolean; olderThanDays?: number; label: string };

const fileHint = () => t('chat.manager.fileHint');

function requestText(r: ChatDeleteRequest): string {
  if (r.kind === 'one') return t('chat.manager.deleteOne', { title: r.title || t('chat.manager.untitled') });
  if (r.kind === 'many') return t('chat.manager.deleteMany', { n: r.ids.length });
  return t('chat.manager.deleteFilter', { label: r.label });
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
        notify(removal.skipped.length ? t('chat.manager.nothingDeleted', { reasons: removal.skipped.map((s) => s.reason).join('; ') }) : t('chat.manager.nothingMatched'), 'info');
        return;
      }
      setToast({ removal, until: Date.now() + removal.undoMs });
    } catch (e) {
      const text = errorText(e);
      if (onCuratorRefused && /чат куратора|curator chat/i.test(text)) onCuratorRefused(); // i18n-ok: server error text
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
      notify(t('chat.manager.restored'), 'ok');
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
  useLang();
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
        {t('chat.manager.alsoFile')}
      </label>
      <p className="muted small">
        {fileHint()} {t('chat.manager.protected')}
      </p>
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          {t('common.cancel')}
        </button>
        <button
          className="btn danger"
          onClick={() => onConfirm(files)}
        >
          {t('common.delete')}
        </button>
      </div>
    </dialog>
  );
}

function UndoToast({ removal, until, onUndo, onDone }: { removal: ChatRemoval; until: number; onUndo: () => void; onDone: () => void }) {
  useLang();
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
  const what = n === 1 ? t('chat.manager.deletedOne', { title: removal.removed[0]?.title ?? '' }) : t('chat.manager.deletedMany', { n });
  return (
    <div
      className="undo-toast"
      role="status"
    >
      <span className="ellipsis">
        {what}
        {removal.files ? ` ${t('chat.manager.withFiles')}` : ''}
        {removal.skipped.length ? ` · ${t('chat.manager.skipped', { n: removal.skipped.length })}` : ''}
      </span>
      <button
        className="btn small"
        onClick={onUndo}
      >
        {t('chat.manager.undo', { s: Math.ceil(left / 1000) })}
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
  useLang();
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
        {chats.data ? t('chat.manager.summary', { n: list.length, size: formatSize(totalSize) }) : chats.error ?? t('common.loading')}
      </div>
      <div className="chats-actions">
        <button
          className="btn small"
          disabled={emptyCount === 0}
          onClick={() => onDelete({ kind: 'filter', project: projectId, emptyOnly: true, label: t('chat.manager.emptyLabel', { n: emptyCount }) })}
          title={t('chat.manager.emptyTitle')}
        >
          {t('chat.manager.deleteEmpty', { n: emptyCount })}
        </button>
        <button
          className="btn small"
          disabled={oldCount === 0}
          onClick={() => onDelete({ kind: 'filter', project: projectId, olderThanDays: 30, label: t('chat.manager.oldLabel', { n: oldCount }) })}
        >
          {t('chat.manager.older', { n: oldCount })}
        </button>
        <span className="grow" />
        <button
          className="btn small danger"
          disabled={checked.size === 0}
          onClick={() => onDelete({ kind: 'many', ids: [...checked] })}
        >
          <Icon name="trash" /> {t('chat.manager.deleteSelected', { n: checked.size })}
        </button>
      </div>
      <div className="chats-table">
        <label className="chats-row chats-head">
          <input
            type="checkbox"
            checked={allOn}
            disabled={selectable.length === 0}
            onChange={() => setChecked(allOn ? new Set() : new Set(selectable.map((c) => c.sdkSessionId)))}
            aria-label={t('chat.manager.selectAll')}
          />
          <span className="grow">{t('chat.manager.colChat')}</span>
          <span className="chats-num">{t('chat.manager.colTurns')}</span>
          <span className="chats-num">{t('chat.manager.colSize')}</span>
          <span className="chats-date">{t('chat.manager.colWhen')}</span>
          <span className="chats-trash" />
        </label>
        {list.map((c) => (
          <label
            key={c.sdkSessionId}
            className={`chats-row${c.locked ? ' locked' : ''}`}
            title={c.locked ?? `${c.sdkSessionId}\n${t('chat.manager.created', { time: formatFullTime(c.createdAt) })}\n${t('chat.manager.lastActive', { time: formatFullTime(c.lastActiveAt) })}`}
          >
            <input
              type="checkbox"
              checked={checked.has(c.sdkSessionId)}
              disabled={Boolean(c.locked)}
              onChange={() => toggle(c.sdkSessionId)}
            />
            <span className="grow chats-title">
              <span className="ellipsis">{c.title || t('chat.manager.untitled')}</span>
              <span className="chats-tags">
                {c.taskKey && <span className="chip">{c.taskKey}</span>}
                {c.live && <span className="chip ok">{t('chat.manager.tagOpen')}</span>}
                {c.empty && <span className="chip">{t('chat.manager.tagEmpty')}</span>}
                {!c.transcript && <span className="chip">{t('chat.manager.tagNoFile')}</span>}
                {c.locked && <span className="chip warn">{t('chat.manager.tagLocked')}</span>}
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
              title={t('chat.manager.openTitle')}
            >
              {t('common.open')}
            </button>
            {c.transcript && (
              <button
                className="icon-btn"
                onClick={(e) => {
                  e.preventDefault();
                  setReading(c);
                }}
                title={t('chat.manager.readTitle')}
                aria-label={t('chat.manager.readLabel')}
              >
                <Icon name="note" />
              </button>
            )}
            {onAdopt && c.canAdopt && (
              <button
                className="btn small ghost"
                onClick={(e) => {
                  e.preventDefault();
                  if (confirm(t('chat.manager.adoptConfirm', { title: c.title || t('chat.manager.untitled') }))) onAdopt(c.sdkSessionId);
                }}
                title={t('chat.manager.adoptTitle')}
              >
                {t('chat.manager.adopt')}
              </button>
            )}
            <button
              className="icon-btn chats-trash"
              disabled={Boolean(c.locked)}
              onClick={(e) => {
                e.preventDefault();
                onDelete({ kind: 'one', id: c.sdkSessionId, title: c.title });
              }}
              title={c.locked ?? t('chat.empty.deleteTitle')}
              aria-label={t('chat.empty.deleteLabel')}
            >
              <Icon name="trash" />
            </button>
          </label>
        ))}
        {chats.data && list.length === 0 && <div className="empty-small">{t('chat.manager.none')}</div>}
      </div>
      <p className="muted small">{fileHint()}</p>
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
  useLang();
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
      <h2 className="ellipsis">{chat.title || t('chat.manager.untitled')}</h2>
      <div className="muted small">
        <span title={formatFullTime(chat.lastActiveAt)}>{formatTime(chat.lastActiveAt)}</span>
        {chat.turns !== undefined ? ` · ${t('chat.manager.turns', { n: chat.turns })}` : ''}
        {items.data?.older ? ` · ${t('chat.manager.earlierMore', { n: items.data.older })}` : ''}
      </div>
      <div className="chat-reader-log">
        {items.error && <div className="banner error">{items.error}</div>}
        {!items.data && !items.error && <div className="muted small">{t('common.loading')}</div>}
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
        {items.data && items.data.items.length === 0 && <div className="empty-small">{t('chat.manager.noMessages')}</div>}
      </div>
      <div className="dialog-actions">
        {onCurator && (
          <button
            className="btn"
            onClick={onCurator}
            title={t('chat.manager.curatorTitle')}
          >
            ★ {t('chat.roles.curator')}
          </button>
        )}
        {actions?.(() => dialog.current?.close())}
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          {t('common.close')}
        </button>
      </div>
    </dialog>
  );
}

/** Раздел настроек «Чаты»: все чаты выбранного проекта — открыть в панели, прочитать, удалить. */
export function ChatsSettings({ projects }: { projects: { id: string; name: string }[] }) {
  useLang();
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
        <h2>{t('chat.manager.title')}</h2>
        <select
          className="select small"
          value={projectId}
          onChange={(e) => setProjectId(e.target.value)}
          aria-label={t('chat.manager.project')}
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
        {t('chat.manager.intro')}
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
                notify(t('chat.manager.adopted'), 'ok');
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
