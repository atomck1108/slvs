// Действия панели с сессией: запуск, отправка, ответы на разрешения, режим и модель, закрытие,
// очистка истории, починка куратора.
import type { DeskContextValue } from '../../desk.ts';
import { useCallback, useEffect, useRef, useState } from 'react';
import type { ChatAttachment, ChatItem, ChatRemoval, PermissionAnswer, PermissionModeName, RouterDecision, SessionState } from '../../../../shared/types.ts';
import { api, errorText } from '../../api.ts';
import { t } from '../../i18n/index.ts';
import { openTaskChat } from '../../taskChat.ts';
import { messageFiles, prepareAttachment } from '../Attachments.tsx';
import { sendClaudeMessage } from '../ClaudeStop.tsx';
import type { QueueAction } from '../ChatItems.tsx';
import type { ChatDeleteRequest, useChatDelete } from '../ChatsManager.tsx';
import type { ClearKind } from './chatRoles.ts';

type Notify = DeskContextValue['notify'];

/** Отправка из поля ввода: `keep` — вложения прежнего сообщения (уже на сервере), `replace` — правка:
 *  текст сообщения, которое отправка заменяет. */
export interface SendOptions {
  keep?: ChatAttachment[];
  replace?: string;
}

export function useSessionCommands(o: {
  projectId: string;
  taskKey: string | null;
  selected: string | null;
  setSelected: (id: string | null) => void;
  ended: boolean;
  curatorChat: boolean;
  mode: PermissionModeName | '';
  setMode: (m: PermissionModeName | '') => void;
  model: string;
  setModel: (m: string) => void;
  lastModel: string | null | undefined;
  sessionModel: string | null;
  reloadSessions: () => Promise<unknown>;
  notify: Notify;
  /** Прежнее сообщение уже убрано, а исправленное не ушло: текст и вложения — обратно в поле. */
  onDraft?: (text: string, attachments: ChatAttachment[]) => void;
}) {
  const { projectId, taskKey, selected, setSelected, ended, curatorChat, mode, model, reloadSessions, notify } = o;
  const onDraft = useRef(o.onDraft);
  onDraft.current = o.onDraft;
  const [starting, setStarting] = useState(false);
  // Подъём куратора в пути (после перезапуска панели — секунды): второй вызов ждёт тот же, отправка из
  // поля ввода уходит в поднятую сессию. `woken` — поднятая здесь сессия, пока список чатов о ней не знает.
  const waking = useRef<Promise<string> | null>(null);
  const [curatorWaking, setCuratorWaking] = useState(false);
  const [woken, setWoken] = useState<string | null>(null);
  const openCurator = useCallback((): Promise<string> => {
    if (waking.current) return waking.current;
    setCuratorWaking(true);
    const p = api<SessionState>(`/api/p/${projectId}/board/curator`, { json: {} })
      .then((st) => {
        setWoken(st.id);
        setSelected(st.id);
        void reloadSessions();
        return st.id;
      })
      .finally(() => {
        waking.current = null;
        setCuratorWaking(false);
      });
    waking.current = p;
    return p;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projectId]);
  const start = useCallback(
    async (resume?: string, firstText?: string): Promise<string> => {
      setStarting(true);
      try {
        // «Авто»: модель новой сессии выбирает маршрутизатор (Grok) по первому сообщению.
        // Продолжение разговора — на его последней модели (решает сервер), не на выборе в панели.
        let chosen = resume ? '' : model === 'auto' ? '' : model || o.lastModel || '';
        if (!resume && model === 'auto' && firstText) {
          try {
            const d = await api<RouterDecision>('/api/router/choose', { json: { project: projectId, text: firstText } });
            if (d.model && !d.fallback) {
              chosen = d.model;
              notify(t('chat.cmd.routerChose', { model: d.model, reason: d.reason }), 'info');
            } else notify(t('chat.cmd.routerNone', { reason: d.reason }), 'info');
          } catch (e) {
            notify(t('chat.cmd.routerDown', { error: errorText(e) }), 'error');
          }
        }
        const state = await api<SessionState>('/api/claude/sessions', {
          json: { projectId, taskKey, resume, permissionMode: mode || undefined, model: chosen || undefined },
        });
        setSelected(state.id);
        void reloadSessions();
        return state.id;
      } finally {
        setStarting(false);
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [projectId, taskKey, mode, model, o.lastModel, reloadSessions, notify],
  );
  const startRef = useRef(start);
  startRef.current = start;

  // Сообщение ушло в закрытый чат куратора: сервер поднимает его — видно, что идёт.
  const [reviving, setReviving] = useState(false);
  // Отправка или откат ещё в пути (ход на сервере начнётся чуть позже): править последнее сообщение рано.
  const [inFlight, setInFlight] = useState(0);
  const flight = (d: number) => setInFlight((n) => n + d);
  // Убрать последнее сообщение владельца и ответ на него (`POST …/rewind`): сервер обрезает разговор и
  // перезапускает сессию с `--resume` — чат переходит на новую. `expect` — текст сообщения в ленте.
  const rewindTo = useCallback(
    async (expect: string): Promise<string> => {
      if (!selected) throw new Error(t('chat.cmd.notOpen'));
      const r = await api<{ id: string; removed: ChatItem }>(`/api/claude/sessions/${selected}/rewind`, { json: { text: expect } });
      setSelected(r.id);
      void reloadSessions();
      return r.id;
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [selected, reloadSessions],
  );
  const rewind = useCallback(
    async (expect: string): Promise<boolean> => {
      flight(1);
      try {
        await rewindTo(expect);
        notify(t('chat.cmd.deleted'), 'ok');
        return true;
      } catch (e) {
        notify(errorText(e), 'error');
        return false;
      } finally {
        flight(-1);
      }
    },
    [rewindTo, notify],
  );

  const send = useCallback(
    async (text: string, withContext: boolean, files: File[] = [], opts: SendOptions = {}): Promise<boolean> => {
      // Чат куратора закрыт: сообщение уходит в его id, сервер поднимает куратора (`--resume` или
      // новый разговор с передачей дел) и отвечает, в какую сессию оно ушло.
      const toDeadCurator = curatorChat && ended && Boolean(selected);
      const keep = opts.keep ?? [];
      let replaced: string | null = null;
      flight(1);
      try {
        // Правка: прежнее сообщение (и ответ на него) убирается, исправленное уходит в перезапущенную сессию.
        if (opts.replace !== undefined) replaced = await rewindTo(opts.replace);
        const attachments = await Promise.all(files.map(prepareAttachment));
        // Больше 10 файлов — пачками заранее, сообщение одно (`messageFiles`).
        const sentFiles = await messageFiles(projectId, attachments);
        // Вложения прежнего сообщения уже на сервере — ссылками.
        const uploaded = [...keep.map((a) => a.url), ...(sentFiles.uploaded ?? [])];
        if (uploaded.length) sentFiles.uploaded = uploaded;
        // Куратор ещё поднимается — сообщение ждёт его и уходит ему, а не запускает отдельную сессию.
        const id = replaced ?? (selected && (!ended || toDeadCurator) ? selected : waking.current ? await waking.current : await start(undefined, text));
        if (toDeadCurator) setReviving(true);
        let sent: Awaited<ReturnType<typeof sendClaudeMessage>>;
        try {
          sent = await sendClaudeMessage(id, { text, withContext, ...sentFiles });
        } catch (e) {
          if (!toDeadCurator) throw e;
          // Сервер этой сессии уже не знает (перезапуск панели) — поднять куратора и отправить ему.
          const live = await openCurator();
          sent = await sendClaudeMessage(live, { text, withContext, ...sentFiles });
          sent.sessionId ??= live;
        } finally {
          setReviving(false);
        }
        // Сообщение ушло в другую сессию (подъём закрытого куратора, новая часть разговора) — туда же и чат.
        if (sent.sessionId && sent.sessionId !== id) {
          setSelected(sent.sessionId);
          void reloadSessions();
        }
        const notes = attachments.filter((a) => a.note).map((a) => `${a.name}: ${a.note}`);
        if (notes.length) notify(notes.join('\n'), 'info');
        // Claude остановлен на пороге лимита: сообщение в очереди, уйдёт само после сброса.
        if (sent.queued) notify(sent.text ?? t('chat.cmd.queuedStopped'), 'info');
        return true;
      } catch (e) {
        if (replaced) {
          // Чат уже на новой сессии (поле ввода — новое): текст и вложения возвращаем туда.
          notify(t('chat.cmd.editNotSent', { error: errorText(e) }), 'error');
          onDraft.current?.(text, keep);
          return true;
        }
        notify(errorText(e), 'error');
        return false;
      } finally {
        flight(-1);
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [selected, ended, start, notify, curatorChat, openCurator, reloadSessions, rewindTo],
  );

  const answer = useCallback(
    async (requestId: string, a: PermissionAnswer) => {
      if (!selected) return;
      try {
        await api(`/api/claude/sessions/${selected}/permission/${requestId}`, { json: a });
      } catch (e) {
        notify(errorText(e), 'error');
      }
    },
    [selected, notify],
  );

  const closeSession = async () => {
    if (!selected) return;
    await api(`/api/claude/sessions/${selected}`, { method: 'DELETE' }).catch(() => {});
    setSelected(null);
    void reloadSessions();
  };

  const changeMode = async (next: PermissionModeName | '') => {
    o.setMode(next);
    if (selected && !ended && next) {
      await api(`/api/claude/sessions/${selected}/mode`, { json: { mode: next } }).catch((e: unknown) =>
        notify(errorText(e), 'error'),
      );
    }
  };

  // Модель открытой сессии меняется сразу (set_model), со следующего хода.
  const changeModel = async (next: string) => {
    o.setModel(next);
    if (next === 'auto') {
      if (selected && !ended) notify(t('chat.cmd.autoNewOnly'), 'info');
      return;
    }
    if (selected && !ended) {
      const r = await api<{ id?: string; restarted?: boolean }>(`/api/claude/sessions/${selected}/model`, { json: { model: next || null } }).catch(
        (e: unknown) => {
          notify(t('chat.cmd.modelNextSession', { error: errorText(e) }), 'error');
          return null;
        },
      );
      // Через границу подписки сессия перезапущена с тем же разговором — перейти на новую.
      if (r?.id && r.id !== selected) setSelected(r.id);
    }
  };

  // Обработчики композера — стабильные: композер под memo и не перерисовывается со стримом.
  const interrupt = useCallback(() => {
    if (selected) void api(`/api/claude/sessions/${selected}/interrupt`, { json: {} }).catch((e: unknown) => notify(errorText(e), 'error'));
  }, [selected, notify]);
  const notifyError = useCallback((text: string) => notify(text, 'error'), [notify]);

  const queueAction = useCallback<QueueAction>(
    (itemId, action) => {
      if (!selected) return;
      const url = `/api/claude/sessions/${selected}/queue/${encodeURIComponent(itemId)}`;
      void (action === 'remove' ? api(url, { method: 'DELETE' }) : api(`${url}/send`, { json: {} })).catch((e: unknown) =>
        notify(errorText(e), 'error'),
      );
    },
    [selected, notify],
  );

  const openTask = async (id: string) => {
    try {
      const st = await openTaskChat(projectId, id);
      if (!st) return;
      setSelected(st.id);
      void reloadSessions();
    } catch (e) {
      notify(errorText(e), 'error');
    }
  };

  return { starting, openCurator, curatorWaking, woken, start, startRef, reviving, inFlight: inFlight > 0, send, rewind, answer, closeSession, changeMode, changeModel, interrupt, notifyError, queueAction, openTask };
}

/** «Очистить историю» и починка куратора: прежний разговор — в «Чаты проекта», на его месте новый. */
export function useHistoryCommands(o: {
  projectId: string;
  selected: string | null;
  setSelected: (id: string | null) => void;
  ended: boolean;
  clearKind: ClearKind | null;
  boardTaskId: string | null;
  sessionModel: string | null;
  model: string;
  currentSdk: string | null;
  title: string;
  chatDelete: ReturnType<typeof useChatDelete>;
  start: () => Promise<string>;
  openTask: (id: string) => Promise<void>;
  reloadSessions: () => Promise<unknown>;
  notify: Notify;
}) {
  const { projectId, selected, setSelected, chatDelete, reloadSessions, notify } = o;
  const askDelete = (r: ChatDeleteRequest) => chatDelete.ask(r);
  // Куратора удалить нельзя — но его можно починить: перезапуск с тем же разговором или новый.
  const repairCurator = async (how: 'restart' | 'reset') => {
    try {
      const r = await api<{ session: SessionState }>(`/api/p/${projectId}/board/curator/${how}`, { json: {} });
      setSelected(r.session.id);
      void reloadSessions();
      notify(how === 'restart' ? t('chat.cmd.curatorRestarted') : t('chat.cmd.curatorCleared'), 'ok');
    } catch (e) {
      notify(errorText(e), 'error');
    }
  };
  const clearHistory = async (dropOld: boolean) => {
    try {
      if (o.clearKind === 'curator') {
        const r = await api<{ session: SessionState; old: ChatRemoval | null }>(`/api/p/${projectId}/board/curator/reset`, {
          json: { delete: dropOld, model: o.sessionModel ?? (o.model && o.model !== 'auto' ? o.model : undefined) },
        });
        setSelected(r.session.id);
        if (r.old && 'undoToken' in r.old) chatDelete.show(r.old);
        notify(t('chat.cmd.curatorCleared'), 'ok');
      } else if (o.clearKind === 'task' && o.boardTaskId) {
        const r = await api<{ old: ChatRemoval | null }>(`/api/p/${projectId}/board/tasks/${encodeURIComponent(o.boardTaskId)}/reset`, {
          json: { delete: dropOld },
        });
        if (r.old && 'undoToken' in r.old) chatDelete.show(r.old);
        notify(t('chat.cmd.taskCleared'), 'ok');
        await o.openTask(o.boardTaskId);
      } else {
        const old = o.currentSdk;
        if (selected && !o.ended) await api(`/api/claude/sessions/${selected}`, { method: 'DELETE' }).catch(() => {});
        if (old && dropOld) askDelete({ kind: 'one', id: old, title: o.title });
        await o.start();
        notify(t('chat.cmd.newChat'), 'ok');
      }
      void reloadSessions();
    } catch (e) {
      notify(errorText(e), 'error');
    }
  };
  return { askDelete, repairCurator, clearHistory };
}

/** «Модель закреплена»: автоматических возвратов на свою модель нет. */
export function useModelLock(selected: string | null, ended: boolean, notify: Notify) {
  const [modelLocked, setModelLocked] = useState(false);
  useEffect(() => {
    setModelLocked(false);
    if (!selected || ended) return;
    // Ответ после переключения на другой чат — уже не про него.
    let stale = false;
    api<{ locked: boolean }>(`/api/claude/sessions/${selected}/model-lock`)
      .then((r) => {
        if (!stale) setModelLocked(r.locked);
      })
      .catch(() => undefined);
    return () => {
      stale = true;
    };
  }, [selected, ended]);
  const toggleModelLock = async () => {
    if (!selected) return;
    try {
      const r = await api<{ locked: boolean }>(`/api/claude/sessions/${selected}/model-lock`, { json: { locked: !modelLocked } });
      setModelLocked(r.locked);
    } catch (e) {
      notify(errorText(e), 'error');
    }
  };
  return { modelLocked, toggleModelLock };
}
