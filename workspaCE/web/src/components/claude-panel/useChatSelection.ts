// Какая сессия открыта в панели: запомненная, первая открытая, куратор доски, фокус извне, преемник.
import { useEffect, useRef, useState, type MutableRefObject } from 'react';
import type { BoardChats, SessionState, StoredSession } from '../../../../shared/types.ts';
import { errorText, useDeskEvents } from '../../api.ts';
import { curatorSuccessor, followCuratorEvent } from '../../curatorChat.ts';
import { boardPick, latestStored, plainPick } from './chatRoles.ts';

/** Какая сессия была открыта в проекте и задаче (до перезагрузки окна). */
const lastChoice = new Map<string, string>();

function rememberChoice(key: string, id: string) {
  lastChoice.delete(key);
  lastChoice.set(key, id);
  if (lastChoice.size > 50) lastChoice.delete(lastChoice.keys().next().value as string);
}

/**
 * Выбор сессии чата `contextKey`. undefined — ещё не выбирали (подхватим открытую сессию), null —
 * пользователь хочет новую. Сессию, открытую здесь в прошлый раз, показываем сразу, не дожидаясь
 * списка сессий.
 */
export function useChoice(contextKey: string) {
  const remembered = useRef(lastChoice.get(contextKey));
  const [choice, setSelected] = useState<string | null | undefined>(remembered.current);
  // Сессия, открытая «в фокусе» (уведомление, ссылка, кнопка чата на доске), — разовый переход:
  // её не запоминаем как выбор этого чата, иначе она открывалась бы и дальше вместо своего чата.
  const focused = useRef<string | null>(null);
  useEffect(() => {
    if (choice && choice !== focused.current) rememberChoice(contextKey, choice);
  }, [contextKey, choice]);
  return { choice, selected: choice ?? null, setSelected, remembered, focused };
}

type Choice = ReturnType<typeof useChoice>;

/** Сам выбирает сессию: при открытии чата, по фокусу извне и когда открытую сменила другая. */
export function useAutoSelect(o: {
  sel: Choice;
  contextKey: string;
  projectId: string;
  taskKey: string | null;
  active: SessionState[] | undefined;
  storedList: StoredSession[] | undefined;
  boardChats: BoardChats | undefined;
  focusSessionId: string | null | undefined;
  onFocusUsed: (() => void) | undefined;
  openCurator: () => Promise<string>;
  startRef: MutableRefObject<(resume?: string, firstText?: string) => Promise<string>>;
  notify: (text: string, kind: 'error') => void;
  reloadSessions: () => Promise<unknown>;
  /** Живая сессия с тем же разговором, что у закрытой открытой (`endedSuccessor`). */
  successorId: string | undefined;
  curatorChat: boolean;
  ended: boolean;
}) {
  const { sel, contextKey, projectId, taskKey, active, boardChats, notify } = o;
  const { choice, selected, setSelected, remembered, focused } = sel;
  const boardMode = Boolean(boardChats);
  const curatorStarted = useRef<string | null>(null);
  // У задачи нет открытой сессии, но разговор по ней был — продолжаем последний, а не начинаем новый
  // (один раз на открытие задачи; «Новая сессия» в списке по-прежнему даёт чистую).
  const autoResumed = useRef<string | null>(null);
  const resumeLatest = (): boolean => {
    if (taskKey === null || autoResumed.current === contextKey) return false;
    const latest = latestStored(o.storedList);
    if (!latest) return false;
    autoResumed.current = contextKey;
    void o.startRef.current(latest.sdkSessionId).catch((e: unknown) => notify(errorText(e), 'error'));
    return true;
  };
  useEffect(() => {
    if (!boardChats) return;
    const pick = boardPick({ board: boardChats, active, choice, remembered: remembered.current, curatorStartedHere: curatorStarted.current === contextKey });
    if (pick) {
      if (pick.forget) lastChoice.delete(contextKey);
      // Разговор куратора есть, процесса нет — поднимаем его один раз: история видна сразу.
      if (pick.to === 'revive') {
        curatorStarted.current = contextKey;
        setSelected(null);
        void o.openCurator().catch((e: unknown) => notify(errorText(e), 'error'));
      } else setSelected(pick.to);
    }
    remembered.current = undefined;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [boardChats, active, choice, contextKey]);
  // Пустой чат поставили сами (открытых сессий не было), а не пользователь «Новой сессией».
  const autoEmpty = useRef(false);
  if (choice) autoEmpty.current = false;
  useEffect(() => {
    if (!active || boardMode) return;
    // Не выбрано или запомненная сессия уже закрыта — как при первом открытии.
    const pick = plainPick({ active, choice, remembered: remembered.current, autoEmpty: autoEmpty.current });
    if (pick) {
      if (pick.forget) lastChoice.delete(contextKey);
      if (pick.to !== 'resume') setSelected(pick.to);
      else if (!resumeLatest()) {
        autoEmpty.current = true;
        setSelected(null);
      }
    }
    remembered.current = undefined;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, choice, contextKey]);
  useEffect(() => {
    if (!o.focusSessionId) return;
    focused.current = o.focusSessionId;
    setSelected(o.focusSessionId);
    // Фокус применён — снять его, чтобы другие чаты (задачи, куратор) открывались своими сессиями.
    o.onFocusUsed?.();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [o.focusSessionId]);
  // Сессию перезапустили на другой модели с тем же разговором — чат переходит на новую сам.
  useEffect(() => {
    if (o.successorId) setSelected(o.successorId);
  }, [o.successorId]); // eslint-disable-line react-hooks/exhaustive-deps
  // Куратора заменили (новая часть разговора, перезапуск, подъём сообщением): у прежней сессии
  // другой разговор, по sdk её не найти — чат переходит на живого куратора проекта.
  const curatorNext = curatorSuccessor({ onCurator: o.curatorChat, ended: o.ended, selected, live: boardChats?.curator.sessionId ?? null });
  useEffect(() => {
    if (curatorNext) setSelected(curatorNext);
  }, [curatorNext]); // eslint-disable-line react-hooks/exhaustive-deps
  // Сервер сообщил о новой сессии куратора — перейти сразу, не дожидаясь списка чатов.
  useDeskEvents((e) => {
    if (e.type !== 'curator-session' || e.project !== projectId) return;
    const to = followCuratorEvent(e, { projectId, boardMode, onCurator: o.curatorChat, selected });
    if (to) setSelected(to);
    void o.reloadSessions();
  });
}
