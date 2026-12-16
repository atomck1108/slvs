// Панель Claude: чат куратора, задачи или проекта. Части — в claude-panel/: поток событий (useSession),
// выбор сессии (useChatSelection), действия (useSessionCommands), шапка (PanelHead), лента (ChatLog),
// композер (Composer), плашки (SessionBars), диалоги (dialogs).
import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { BoardChats, PermissionModeName, SessionUsage, SessionsForContext } from '../../../shared/types.ts';
import { errorText, useApi, useLocalStorage } from '../api.ts';
import { useDesk } from '../desk.ts';
import { LogDialog } from './SessionDiag.tsx';
import { useChatDelete } from './ChatsManager.tsx';
import { providerLabel, useModelChoice, useModels } from './ModelPicker.tsx';
import { modelMismatch } from '../modelMismatch.ts';
import { ext, type ChatExtras, type ChatExtrasInput } from '../ext.ts';
import { ReplyTextContext } from './chatItems/replyText.ts';
import { AgentContext, agentLabel, modelKind, modelRoute } from '../agent.ts';
import { ClaudeStopBanner } from './ClaudeStop.tsx';
import { sessionSpendText, turnSpend } from '../turnSpend.ts';
import { useSession } from './claude-panel/useSession.ts';
import { useAutoSelect, useChoice } from './claude-panel/useChatSelection.ts';
import { useHistoryCommands, useModelLock, useSessionCommands } from './claude-panel/useSessionCommands.ts';
import { usePhoneHead } from './claude-panel/usePhoneHead.ts';
import { canContinue as turnBroken, chatRoles, clearTitle, curatorTail, endWho, endedSuccessor, headTitle } from './claude-panel/chatRoles.ts';
import { setReadingMode } from './claude-panel/layout.ts';
import { PanelHead } from './claude-panel/PanelHead.tsx';
import { HealthBars, SessionBars } from './claude-panel/SessionBars.tsx';
import { CONTINUE_TEXT, ClearHistoryDialog, CuratorRepairDialog, EndSessionDialog, KnowledgeDialog } from './claude-panel/dialogs.tsx';
import { ChatLog, NO_ITEMS, lastOwnMessage } from './claude-panel/ChatLog.tsx';
import type { UserAction } from './ChatItems.tsx';
import { EmptyState } from './claude-panel/EmptyState.tsx';
import { CuratorTail } from './claude-panel/CuratorTail.tsx';
import { Composer, type ComposerDraft } from './claude-panel/Composer.tsx';
import { draftId } from '../chatDrafts.ts';
import { t, useLang } from '../i18n/index.ts';

export interface ClaudeRequest {
  projectId: string;
  taskKey: string | null;
  text: string;
  nonce: number;
}

interface Props {
  projectId: string;
  /** Ключ задачи (у проекта с Redmine — номер Redmine строкой); null — общий чат проекта. */
  taskKey: string | null;
  /**
   * Проект со своей доской: переход из чата задачи к куратору проекта (`app/useChatRouting.ts`: своя запись
   * истории, «назад» возвращает в чат задачи). Аргумент — сессия, из которой ушли.
   */
  onCurator?: (fromSession: string | null) => void;
  /** Подпись задачи в шапке: «#12346 · …». */
  taskLabel: string | null;
  /** Рабочая папка Claude для подсказки. */
  cwd: string | null;
  request: ClaudeRequest | null;
  /** Открыть эту сессию (например, только что запущенного координатора). */
  focusSessionId?: string | null;
  /** Фокус применён: родитель снимает его (переход разовый). */
  onFocusUsed?: () => void;
  onRequestDone: () => void;
  sessionsTick: number;
  /** Растёт с событиями bothub-usage / cursor-usage: перечитать расход сессии. */
  usageTick?: number;
  onClose: () => void;
  /** Панель скрыта: ленту не рисуем (подписка на сессию остаётся). */
  visible?: boolean;
}

/**
 * Панель перерисовывается только со своими данными: App рендерится от событий панели, тостов, ширины
 * окна — это не повод пересобирать ленту, план и композер.
 */
const NO_EXTRAS: ChatExtras = {};
const noExtras = (_: ChatExtrasInput): ChatExtras => NO_EXTRAS;
/** Хук сборки или пустые дополнения (выбор один на всё время работы страницы). `ext` читается при
 * рендере: модуль сборки сам импортирует панель, и при загрузке модуля `ext` ещё не готов. */
function useChatExtras(p: ChatExtrasInput): ChatExtras {
  return (ext.useChatExtras ?? noExtras)(p);
}

export const ClaudePanel = memo(ClaudePanelView, (a, b) => {
  for (const k of Object.keys(b) as (keyof Props)[]) {
    if (a[k] !== b[k]) return false;
  }
  return Object.keys(a).length === Object.keys(b).length;
});

function ClaudePanelView({
  projectId,
  taskKey,
  onCurator: goCurator,
  taskLabel,
  cwd,
  request,
  focusSessionId,
  onFocusUsed,
  onRequestDone,
  sessionsTick,
  usageTick = 0,
  onClose,
  visible = true,
}: Props) {
  useLang();
  const { notify } = useDesk();
  const sessions = useApi<SessionsForContext>(
    `/api/claude/sessions?project=${projectId}&task=${encodeURIComponent(taskKey ?? 'none')}`,
    sessionsTick,
  );
  const contextKey = `${projectId}:${taskKey ?? ''}`;
  const draftKey = draftId(projectId, taskKey);
  const sel = useChoice(contextKey);
  const { selected, setSelected } = sel;
  const [mode, setMode] = useLocalStorage<PermissionModeName | ''>('desk.claudeMode', '');
  // Подробно показывать инструменты: каждый вызов отдельной строкой с сырым вводом (прежний вид). Своё у каждого зрителя.
  const [verboseTools, setVerboseTools] = useLocalStorage<boolean>('desk.verboseTools', false);
  const [model, setModel] = useModelChoice(projectId);
  const models = useModels(projectId);
  const { view, loadOlder, reconnecting } = useSession(selected);

  const active = sessions.data?.active;
  // Чат задачи своей доски (страница `agtx:<id>`, номер Redmine, `board:<id>`): сервер отдаёт под
  // этим ключом сессию агента задачи (`app.rs`, `claude_sessions`) — второго чата у задачи нет.
  // Проект со своей доской: чат проекта один — куратор; задачи — свои чаты (Rust-сервер).
  const boardChats: BoardChats | undefined = taskKey === null ? sessions.data?.board : undefined;
  const reloadSessions = sessions.reload;
  const status = view.state?.status;
  const ended = view.gone || status === 'closed' || status === 'error';
  // Лента относится к открытой сессии (после смены id первый рендер ещё со старой).
  const mine = view.sid === selected;
  const roles = chatRoles({
    projectId,
    taskKey,
    taskLabel,
    boardChats,
    selected,
    viewSid: view.sid,
    state: view.state,
    canGoCurator: Boolean(goCurator),
    sessionsLoaded: Boolean(sessions.data),
  });
  const { boardMode, curatorChat, boardTaskId, boardTask, onCurator, clearKind } = roles;
  const sessionModel = view.state?.model ?? null;
  // Текст для поля ввода: правка последнего сообщения или возврат неотправленного исправления.
  const [draft, setDraft] = useState<ComposerDraft | null>(null);
  const dropDraft = useCallback(() => setDraft(null), []);

  const cmd = useSessionCommands({
    projectId,
    taskKey,
    selected,
    setSelected,
    ended,
    curatorChat,
    mode,
    setMode,
    model,
    setModel,
    lastModel: models.data?.lastModel,
    sessionModel,
    reloadSessions,
    notify,
    onDraft: (text, attachments) => setDraft({ text, attachments }),
  });
  const { send, start } = cmd;

  // «Изменить» и «Удалить» — только у последнего сообщения владельца и только между ходами: правка
  // обрезает разговор и перезапускает сессию, посреди ответа модели это оборвало бы ход.
  const lastOwn = mine ? lastOwnMessage(view.items) : undefined;
  const editBlock = !selected || ended
    ? t('chat.panel.editClosed')
    : status !== 'idle' || cmd.inFlight
      ? t('chat.panel.editBusy')
      : null;
  const editState = useRef({ lastOwn, editBlock });
  editState.current = { lastOwn, editBlock };
  const editLast = useCallback((): boolean => {
    const { lastOwn: m, editBlock: block } = editState.current;
    if (!m) return false;
    if (block) {
      notify(block, 'info');
      return false;
    }
    setDraft({ text: m.text, attachments: m.attachments ?? [], replace: m.text });
    return true;
  }, [notify]);
  const { rewind } = cmd;
  const userAction = useCallback<UserAction>(
    (action) => {
      const { lastOwn: m, editBlock: block } = editState.current;
      if (!m) return;
      if (block) {
        notify(block, 'info');
        return;
      }
      if (action === 'edit') editLast();
      else if (confirm(t('chat.panel.deleteLastConfirm'))) void rewind(m.text);
    },
    [notify, editLast, rewind],
  );
  useAutoSelect({
    sel,
    contextKey,
    projectId,
    taskKey,
    active,
    storedList: sessions.data?.stored,
    boardChats,
    focusSessionId,
    onFocusUsed,
    openCurator: cmd.openCurator,
    startRef: cmd.startRef,
    notify,
    reloadSessions,
    successorId: endedSuccessor(active, view.state, ended, selected)?.id,
    curatorChat,
    ended,
  });

  // Расход BotHub и Cursor по ходам (только Rust-сервер; у TS маршрута нет — просто пусто).
  const sdkId = view.state?.sdkSessionId;
  const usageIds = selected ? [selected, sdkId].filter(Boolean).join(',') : null;
  const usage = useApi<SessionUsage>(usageIds ? `/api/usage/session?ids=${encodeURIComponent(usageIds)}` : null, usageTick);
  const resultsKey = view.items
    .filter((i) => i.kind === 'result')
    .map((i) => `${i.id}@${i.ts}`)
    .join(',');
  // Пересчёт только с новыми result и записями расхода, а не на каждую дельту текста.
  const spend = useMemo(() => turnSpend(view.items, usage.data), [resultsKey, usage.data]); // eslint-disable-line react-hooks/exhaustive-deps
  const sessionSpend = useMemo(() => sessionSpendText(usage.data), [usage.data]);
  // Ранние элементы (older) ещё на сервере — значит, разговор уже был.
  const hasUserMessages = view.older > 0 || view.items.some((i) => i.kind === 'user');

  // Запрос из карточки задачи («Взять в работу», «Сделать с Claude»).
  const handled = useRef<number | null>(null);
  useEffect(() => {
    if (!request || handled.current === request.nonce || request.taskKey !== taskKey || request.projectId !== projectId) return;
    handled.current = request.nonce;
    void send(request.text, taskKey !== null);
    onRequestDone();
  }, [request, taskKey, projectId, send, hasUserMessages, onRequestDone]);

  const [ending, setEnding] = useState(false);
  const [logOpen, setLogOpen] = useState(false);
  const [knowledgeOpen, setKnowledgeOpen] = useState(false);
  const [clearing, setClearing] = useState(false);
  const stored = sessions.data?.stored ?? [];
  const currentSdk = mine ? (view.state?.sdkSessionId ?? null) : null;
  const [repairOpen, setRepairOpen] = useState(false);
  const chatDelete = useChatDelete(
    (removed) => {
      // Удалили открытый сейчас чат — его процесс закрыт: показываем «новую сессию».
      if (currentSdk && removed.includes(currentSdk)) setSelected(null);
      void reloadSessions();
    },
    notify,
    () => setRepairOpen(true),
  );
  const history = useHistoryCommands({
    projectId,
    selected,
    setSelected,
    ended,
    clearKind,
    boardTaskId,
    sessionModel,
    model,
    currentSdk,
    title: view.state?.title ?? '',
    chatDelete,
    start: () => start(),
    openTask: cmd.openTask,
    reloadSessions,
    notify,
  });

  useEffect(() => {
    if (roles.needSlots) void sessions.reload();
  }, [roles.needSlots]); // eslint-disable-line react-hooks/exhaustive-deps
  const lastItem = mine ? view.items[view.items.length - 1] : undefined;
  const canContinue = turnBroken(lastItem, status);
  // Выбор модели нового чата — последняя модель, на которой работали (в сессию не пишется).
  useEffect(() => {
    if (sessionModel && model !== 'auto' && sessionModel !== model) setModel(sessionModel);
  }, [sessionModel]); // eslint-disable-line react-hooks/exhaustive-deps
  const { modelLocked, toggleModelLock } = useModelLock(selected, ended, notify);
  // Кто отвечает: модель открытой сессии (по init и ответам CLI — «авто» и смена на ходу видны сразу),
  // без сессии — выбранная для новой или модель проекта из настроек.
  // «Авто» — модель выберет Grok по первому сообщению; до этого подпись — по модели проекта.
  const agentModel = selected ? sessionModel : (model !== 'auto' ? model : '') || models.data?.defaultModel || null;
  // Семейство (значок) и маршрут (кто платит, оттенок): `bothub/claude-…` — «Claude · Bothub».
  const family = modelKind(agentModel, models.data?.models);
  const route = modelRoute(agentModel, models.data?.models);
  const agent = agentLabel(agentModel, models.data?.models, providerLabel);
  // Запросы уходят не той модели, что выбрана (процесс на другой стороне подписки, ответ провайдера).
  const mismatch = selected && !ended ? modelMismatch(view.state) : null;
  // Чат куратора без живой ленты (подъём после перезапуска, снимок в пути) — хвост его прошлого
  // разговора; пока список чатов не пришёл, неизвестно, куратор ли это, — не рисуем и пустой новый чат.
  const tailSdk = curatorTail({ board: boardChats, selected, feedReady: mine && (Boolean(view.state) || view.gone), woken: cmd.woken });
  const listPending = sel.choice === undefined && !sessions.data && !sessions.error;
  // Поле ввода не пересоздаётся, когда поднятая сессия куратора сменила пустой выбор: набранное и фокус остаются.
  const composerKey = selected && selected !== cmd.woken ? selected : 'new';
  const phone = usePhoneHead();
  const { narrow } = phone;
  const head = headTitle(roles, agent, taskLabel);

  // Дополнения сборки: док над лентой, кнопка у поля ввода, фильтр текста ответов.
  const onText = useCallback((text: string) => send(text, taskKey !== null), [send, taskKey]);
  const extras = useChatExtras({
    curatorChat,
    curatorPage: Boolean(onCurator && !selected),
    narrow,
    visible: Boolean(visible),
    projectId,
    session: selected,
    items: mine ? view.items : NO_ITEMS,
    tasks: boardChats?.tasks,
    onText,
  });

  return (
    <AgentContext.Provider value={agent}>
    <div
      className="claude chat-panel"
      ref={phone.rootRef}
      // Телефон: поле ввода в фокусе — шапка с кнопками видна.
      onFocus={(e) => {
        if ((e.target as Element).closest('.composer')) setReadingMode(e.currentTarget, false);
      }}
    >
      <PanelHead
        projectId={projectId}
        state={view.state}
        selected={selected}
        ended={ended}
        models={models.data}
        sessionModel={sessionModel}
        agentModel={agentModel}
        agent={agent}
        family={family}
        route={route}
        mismatch={mismatch}
        title={head.title}
        sub={head.sub}
        boardMode={boardMode}
        planTaskId={roles.planTaskId}
        chatPlan={roles.chatPlan}
        curatorButton={roles.curatorButton}
        clearKind={clearKind}
        narrow={narrow}
        drawerOpen={phone.drawerOpen}
        fullscreen={phone.fullscreen}
        modelLocked={modelLocked}
        verboseTools={verboseTools}
        mode={mode}
        model={model}
        onToggleDrawer={phone.toggleDrawer}
        onToggleFs={phone.toggleFs}
        onToggleLock={() => void toggleModelLock()}
        onVerbose={setVerboseTools}
        onKnowledge={() => setKnowledgeOpen(true)}
        onLog={() => setLogOpen(true)}
        onClear={() => setClearing(true)}
        onEnd={() => setEnding(true)}
        onCurator={() => goCurator?.(selected)}
        onMode={(m) => void cmd.changeMode(m)}
        onModel={(m) => void cmd.changeModel(m)}
        onClose={onClose}
      />

      <ReplyTextContext.Provider value={extras.replyText ?? null}>
      <div
        className={extras.hostClass}
        style={extras.hostClass ? undefined : { display: 'contents' }}
      >
      {extras.dock}
      {!visible ? null : tailSdk ? (
        <CuratorTail
          sdk={tailSdk}
          waking={cmd.curatorWaking || Boolean(selected)}
          verboseTools={verboseTools}
        />
      ) : selected ? (
        <ChatLog
          key={`log:${selected}`}
          items={mine ? view.items : NO_ITEMS}
          older={mine ? view.older : 0}
          loadOlder={loadOlder}
          answer={cmd.answer}
          spend={spend}
          running={status === 'running'}
          queueAction={cmd.queueAction}
          ended={ended}
          verboseTools={verboseTools}
          userAction={userAction}
          userBlock={editBlock}
        />
      ) : listPending ? (
        <div className="chat-wrap" />
      ) : (
        <EmptyState
          taskLabel={taskLabel}
          cwd={cwd}
          curator={boardMode}
          stored={boardMode ? [] : stored}
          onResume={(id) => void start(id).catch((e: unknown) => notify(errorText(e), 'error'))}
          onDelete={(s) => history.askDelete({ kind: 'one', id: s.sdkSessionId, title: s.title })}
          onManage={() => {
            location.hash = '#/p/_chats/settings';
          }}
        />
      )}
      </div>
      </ReplyTextContext.Provider>

      <SessionBars
        projectId={projectId}
        state={view.state}
        mine={mine}
        ended={ended}
        canContinue={canContinue}
        onResume={(sdk) => void start(sdk)}
        onRestarted={(id) => {
          setSelected(id);
          void reloadSessions();
        }}
        onContinue={() => void send(CONTINUE_TEXT, false)}
      />
      {ending && selected && (
        <EndSessionDialog
          who={endWho(roles)}
          running={status === 'running' || status === 'waiting'}
          onConfirm={() => {
            setEnding(false);
            void cmd.closeSession();
          }}
          onClose={() => setEnding(false)}
        />
      )}
      {clearing && clearKind && (
        <ClearHistoryDialog
          kind={clearKind}
          title={clearTitle(roles, taskLabel)}
          working={Boolean(boardTask?.working) || status === 'running'}
          onConfirm={(drop) => {
            setClearing(false);
            void history.clearHistory(drop);
          }}
          onClose={() => setClearing(false)}
        />
      )}
      {repairOpen && (
        <CuratorRepairDialog
          onRestart={() => {
            setRepairOpen(false);
            void history.repairCurator('restart');
          }}
          onReset={() => {
            setRepairOpen(false);
            void history.repairCurator('reset');
          }}
          onClose={() => setRepairOpen(false)}
        />
      )}
      {knowledgeOpen && (
        <KnowledgeDialog
          projectId={projectId}
          onClose={() => setKnowledgeOpen(false)}
        />
      )}
      <HealthBars
        projectId={projectId}
        selected={selected}
        state={view.state}
        items={view.items}
        lastEventAt={view.lastEventAt ?? 0}
        mine={mine}
        ended={ended}
        reviving={cmd.reviving}
        reconnecting={reconnecting}
        agent={agent}
        models={models.data}
        compact={narrow}
        onLog={() => setLogOpen(true)}
        onNotify={notify}
      />
      {chatDelete.dialog}
      {chatDelete.toast}
      {logOpen && selected && (
        <LogDialog
          sessionId={selected}
          onClose={() => setLogOpen(false)}
          onNotify={notify}
        />
      )}
      <ClaudeStopBanner
        sessionId={selected && !ended ? selected : null}
        model={selected && !ended && mine ? (view.state?.model ?? model) : model}
        models={models.data?.models}
        onChangeModel={(m) => void cmd.changeModel(m)}
        onNotify={notify}
      />
      <Composer
        key={composerKey}
        projectId={projectId}
        draftKey={draftKey}
        hasTask={taskKey !== null}
        running={status === 'running'}
        disabled={cmd.starting}
        onSend={send}
        draft={draft}
        onDraftTaken={dropDraft}
        onEditLast={editLast}
        onInterrupt={cmd.interrupt}
        onError={cmd.notifyError}
        imageWarning={
          view.state?.imagesRejectedBy && view.state.imagesRejectedBy === view.state.model
            ? t('chat.panel.imagesRejected', { model: view.state.model })
            : null
        }
        cost={view.state?.costUsd ?? 0}
        spend={sessionSpend}
        talk={extras.composerButton ?? null}
      />
    </div>
    </AgentContext.Provider>
  );
}
