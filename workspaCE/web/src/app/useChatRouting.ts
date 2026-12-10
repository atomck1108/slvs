import { useCallback, useEffect, useRef, useState, type RefObject } from 'react';
import type { ProjectInfo, SessionState } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { t } from '../i18n/index.ts';
import { boardChatKey, chatEntryOf, curatorJump, onDraftTaskChat, onFinishedTaskChat, openTaskChat, withChatEntry, type ChatEntry, type FinishedTaskChat } from '../taskChat.ts';
import { chatNavState, depthOf, isChatEntry, stepsToPage } from '../navHistory.ts';
import type { ClaudeRequest } from '../components/ClaudePanel.tsx';
import type { TaskChatTarget, ToastTone } from '../desk.ts';
import { clip, parseHash, type Route } from './route.ts';
import type { usePhoneHistory } from './usePhoneHistory.ts';

interface ChatRoutingDeps {
  route: Route;
  routeRef: RefObject<Route>;
  narrow: boolean;
  claudeOpen: boolean;
  setClaudeOpen: (open: boolean) => void;
  nav: ReturnType<typeof usePhoneHistory>;
  notify: (text: string, tone?: ToastTone) => void;
  projects: ProjectInfo[] | null;
}

/**
 * Какой чат в панели Claude и как до него дойти: чат места или чат поверх страницы, сессия в фокусе,
 * запросы к Claude, переходы к куратору и чатам задач с записями истории («назад»).
 */
export function useChatRouting({ route, routeRef, narrow, claudeOpen, setClaudeOpen, nav, notify, projects }: ChatRoutingDeps) {
  const { chatPushed, depthRef, restoreChat, goHash, pushChat } = nav;
  // Сессия в фокусе — вместе с проектом, к которому относится: при смене проекта чужая сессия не открывается.
  const [focus, setFocus] = useState<{ id: string; project: string } | null>(null);
  const setFocusSession = useCallback((id: string) => setFocus({ id, project: parseHash(location.hash).project }), []);
  const focusSession = focus && focus.project === route.project ? focus.id : null;
  // Чат применил фокус — он разовый (иначе каждый чат проекта открывал бы ту же сессию).
  const clearFocus = useCallback(() => setFocus(null), []);

  const [request, setRequest] = useState<ClaudeRequest | null>(null);
  // Стабильные обработчики: ClaudePanel под memo и не перерисовывается с каждым рендером App.
  const requestDone = useCallback(() => setRequest(null), []);

  const askClaude = useCallback(
    (taskKey: string | number | null, text: string) => {
      setRequest({ projectId: routeRef.current.project, taskKey: taskKey === null ? null : String(taskKey), text, nonce: Date.now() });
      // Запрос — в чат задачи этой страницы: чат, открытый поверх страницы, уступает ему место.
      pushChat({ project: routeRef.current.project, page: true, key: null, session: null });
      setPlace(null);
      setClaudeOpen(true);
    },
    [setClaudeOpen, pushChat],
  );

  // Задача в Done: её прежний разговор — в читалке (`taskChat.ts`), «Продолжить разговор» поднимает агента.
  const [finished, setFinished] = useState<FinishedTaskChat | null>(null);
  useEffect(() => onFinishedTaskChat(setFinished), []);
  // Чат в панели: по умолчанию — чат места (страница задачи — её чат, остальное — куратор или чат
  // проекта). Кнопка «Чат», нажатие на карточку, ссылка «#12» и «Куратор» ставят свой чат поверх
  // страницы; он держится, пока открыта та же страница (`sig` — адрес на момент выбора).
  const routeSig = JSON.stringify(route);
  const [place, setPlace] = useState<{ sig: string; project: string; key: string | null; label: string | null } | null>(null);
  const chatPlace = place && place.sig === routeSig ? place : null;
  const placeRef = useRef(chatPlace);
  placeRef.current = chatPlace;
  /** Какой чат открыт сейчас (для записи истории): чат поверх страницы или чат места. */
  const shownChat = useCallback(
    (session: string | null): ChatEntry => {
      const p = placeRef.current;
      return { project: routeRef.current.project, page: !p, key: p?.key ?? null, session, label: p?.label ?? null };
    },
    [],
  );
  // Сессия в панели (координатор, уведомление, «Ждут решения»): на телефоне — своя запись истории.
  const openSession = useCallback(
    (id: string) => {
      pushChat(shownChat(id));
      setFocusSession(id);
      setClaudeOpen(true);
    },
    [setClaudeOpen, setFocusSession, pushChat, shownChat],
  );
  /**
   * Показать чат: `key` — чат задачи (`board:<id>`, номер Redmine, ключ страницы) или `null` — чат проекта.
   * На телефоне — своя запись истории; `restore` — чат из записи истории («назад»), без новой записи.
   */
  const showChat = useCallback(
    (c: { project: string; key: string | null; label?: string | null; session?: string | null; page?: boolean }, restore = false) => {
      let r = parseHash(location.hash);
      if (r.project !== c.project) {
        const hash = `#/p/${encodeURIComponent(c.project)}/board`;
        goHash(hash);
        r = parseHash(hash);
      }
      if (!restore) pushChat({ project: c.project, page: c.page === true, key: c.page ? null : c.key, session: c.session ?? null, label: c.label ?? null });
      setPlace(c.page ? null : { sig: JSON.stringify(r), project: c.project, key: c.key, label: c.label ?? null });
      if (c.session) setFocus({ id: c.session, project: c.project });
      setClaudeOpen(true);
    },
    [setClaudeOpen, goHash, pushChat],
  );
  const applyEntry = useCallback((e: ChatEntry, restore = false) => {
    if (parseHash(location.hash).project === e.project) showChat(e, restore);
  }, [showChat]);
  restoreChat.current = (e) => applyEntry(e, true);
  // ПК: «назад» после перехода к куратору — снова чат задачи (запись истории помнит, какой).
  // На телефоне записи чатов разбирает обработчик в usePhoneHistory (`popAction`).
  useEffect(() => {
    if (narrow) return;
    const onPop = (ev: PopStateEvent) => {
      const e = chatEntryOf(ev.state);
      if (e) applyEntry(e);
    };
    window.addEventListener('popstate', onPop);
    return () => window.removeEventListener('popstate', onPop);
  }, [narrow, applyEntry]);
  // Телефон: открытый чат — своя запись истории (открыли не переключением — описываем, какой чат
  // показан); закрыли — снимаем всю стопку чатов до страницы, иначе «назад» открывал бы их снова.
  useEffect(() => {
    if (!narrow) return;
    if (claudeOpen && !chatPushed.current) {
      chatPushed.current = true;
      history.pushState(chatNavState(history.state, shownChat(null)), '');
      depthRef.current = depthOf(history.state);
    } else if (!claudeOpen && chatPushed.current) {
      chatPushed.current = false;
      const n = stepsToPage(history.state);
      if (n > 0) history.go(-n);
    }
  }, [claudeOpen, narrow, shownChat]);
  // «Куратор» из чата задачи: живая сессия куратора проекта (та же, что всегда, новой не заводим),
  // своя запись истории — «назад» возвращает в чат задачи.
  const goCurator = useCallback(
    async (fromSession: string | null) => {
      const project = routeRef.current.project;
      try {
        const cur = await api<SessionState>(`/api/p/${encodeURIComponent(project)}/board/curator`, { json: {} });
        const p = placeRef.current;
        const { back, to } = curatorJump({ project, page: !p, key: p?.key ?? null, session: fromSession, label: p?.label ?? null }, cur.id);
        if (narrow) {
          // Запись чата задачи уже описывает его; запись без описания (чат открыт не переключением)
          // дополняем — «назад» вернёт в этот чат задачи с его сессией.
          if (isChatEntry(history.state)) history.replaceState(withChatEntry(history.state, back), '');
          applyEntry(to);
          return;
        }
        history.replaceState(withChatEntry(history.state, back), '');
        history.pushState(withChatEntry(history.state, to), '');
        applyEntry(to);
      } catch (e) {
        notify(t('chat.routing.curatorFail', { error: errorText(e) }), 'error');
      }
    },
    [narrow, applyEntry, notify],
  );

  const continueFinished = (chat: FinishedTaskChat) => {
    void openTaskChat(chat.project, chat.task, true)
      .then((s) => s && showChat({ project: chat.project, key: s.taskKey ?? boardChatKey(chat.task), label: `#${chat.number}`, session: s.id }))
      .catch((e: unknown) => notify(t('chat.routing.continueFail', { number: chat.number, error: errorText(e) }), 'error'));
  };

  // Чат задачи — один на задачу, из любого места. Задача доски: сервер решает, что открыть (живая
  // сессия, продолжение, читалка Done, пустой чат Backlog — `taskChat.ts`); Redmine и задача проекта —
  // чат по их ключу (сервер сводит его к агенту, если задача уже на доске).
  const openChatFor = useCallback(
    (target: TaskChatTarget) => {
      if ('board' in target) {
        void openTaskChat(target.project, target.board)
          .then((s) => s && showChat({ project: target.project, key: s.taskKey ?? boardChatKey(target.board), label: target.label, session: s.id }))
          .catch((e: unknown) => notify(t('chat.routing.taskFail', { error: errorText(e) }), 'error'));
        return;
      }
      if ('redmine' in target) showChat({ project: target.project, key: String(target.redmine), label: target.label ?? `#${target.redmine}` });
      else showChat({ project: target.project, key: target.key, label: target.label });
    },
    [showChat, notify],
  );
  // Задача из Backlog без разговора: пустой чат этой задачи; агента поднимет первое сообщение.
  useEffect(
    () => onDraftTaskChat((d) => showChat({ project: d.project, key: boardChatKey(d.task), label: `#${d.number} · ${clip(d.title)}` })),
    [showChat],
  );
  // Раздел «Чаты» в настройках: открыть сохранённый чат (продолжить его) на странице проекта.
  const openStoredChat = useCallback(
    async (project: string, taskKey: string | null, sdk: string) => {
      try {
        const s = await api<SessionState>('/api/claude/sessions', { json: { projectId: project, taskKey, resume: sdk } });
        const p = projects?.find((x) => x.id === project);
        const hash = p?.kind === 'redmine' ? `#/p/${encodeURIComponent(project)}/tasks` : p?.features.board ? `#/p/${encodeURIComponent(project)}/board` : `#/p/${encodeURIComponent(project)}`;
        goHash(hash);
        showChat({ project, key: s.taskKey ?? taskKey, label: s.title ?? null, session: s.id });
        return true;
      } catch (e) {
        notify(t('chat.routing.chatFail', { error: errorText(e) }), 'error');
        return false;
      }
    },
    [projects, notify, goHash, showChat],
  );

  // «#12» в тексте чата: открыть чат этой задачи в панели (номер находит сервер, `taskChat.ts`).
  // Ссылка из чата другого проекта сначала переключает проект. Не вышло — доска с подсвеченной карточкой.
  const openTaskLink = useCallback(
    (project: string, number: string) => {
      void openTaskChat(project, number)
        .then((s) => s && showChat({ project, key: s.taskKey ?? null, label: `#${number}`, session: s.id }))
        .catch((e: unknown) => {
          notify(t('chat.routing.taskNumFail', { number, error: errorText(e) }), 'error');
          if (parseHash(location.hash).project === project) location.hash = `#/p/${encodeURIComponent(project)}/board?task=${number}`;
        });
    },
    [notify, showChat],
  );

  return {
    focusSession,
    clearFocus,
    request,
    requestDone,
    askClaude,
    finished,
    setFinished,
    chatPlace,
    openSession,
    showChat,
    goCurator,
    continueFinished,
    openChatFor,
    openStoredChat,
    openTaskLink,
  };
}
