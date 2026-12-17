import { useMemo, useRef, useState, type MouseEvent as ReactMouseEvent } from 'react';
import type {
  AgtxTask,
  BoardColumnSettings,
  BoardState,
  ProjectInfo,
  RouterDecision,
  SessionState,
  TaskPriority,
} from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useDesk } from '../desk.ts';
import { t as tr, useLang } from '../i18n/index.ts';
import { relativeTime } from '../format.ts';
import { RedmineRepoStrip, useRedmineCardFilter } from './RedmineBoard.tsx';
import { Icon } from './Icon.tsx';
import { RedmineCards, useRedmineBoard } from './RedmineBoardCards.tsx';
import { extraCount } from '../boardColumns.ts';
import { EMPTY } from '../onboardingText.ts';
import { useModels } from './ModelPicker.tsx';
import { useBoardProgress } from './TaskProgress.tsx';
import { DiffDialog } from './NativeBoard.tsx';
import { opensTaskChat } from './TaskChatButton.tsx';
import { ProjectStatsDialog, TaskStatsDialog } from './BoardMetrics.tsx';
import {
  ColumnSettingsMenu,
  DEFAULT_COLUMN_SETTINGS,
  HiddenColumnsBar,
  columnDropAction,
  layoutColumns,
  columnNeighbours,
  useCardDrag,
} from './BoardPriority.tsx';
import type { CardCtx, CardHandlers, Starting } from './board/cardCtx.ts';
import { CompactCard } from './board/CompactCard.tsx';
import { BoardSettingsDialog, NewTaskDialog, StartDialog } from './board/dialogs.tsx';
import { FullCard } from './board/FullCard.tsx';
import { LAUNCHES, STATUS_LABEL, modelName, nativeActions } from './board/labels.ts';
import { ModelTag } from './board/ModelTag.tsx';
import { useFocusTask } from './board/useFocusTask.ts';
import { useFrozenTasks } from './board/useFrozenTasks.ts';
import { useBoardFx } from '../fx.ts';

interface Props {
  project: ProjectInfo;
  tick: number;
  agentId: string | null;
  onCoordinator: (session: SessionState) => void;
  /** Открыть чат куратора проекта (подсказка на пустой доске). */
  onCurator?: () => void;
}

export function BoardView({ project, tick, agentId, onCurator }: Props) {
  useLang();
  const { notify } = useDesk();
  const board = useApi<BoardState>(`/api/p/${project.id}/board`, tick);
  const cardFilter = useRedmineCardFilter(board.data);
  const progress = useBoardProgress(project.id, tick);
  const [busy, setBusy] = useState<string | null>(null);
  const [newTask, setNewTask] = useState(false);
  const [settings, setSettings] = useState(false);
  const [starting, setStarting] = useState<Starting | null>(null);
  const [diffOf, setDiffOf] = useState<AgtxTask | null>(null);
  // Статистика: `project` — доски, задача — её карточки (`BoardMetrics.tsx`).
  const [statsOf, setStatsOf] = useState<AgtxTask | 'project' | null>(null);
  const models = useModels(project.id);
  const data = board.data;

  // Колонки: настройки доски на сервере.
  // Пока настройки сохраняются, видны уже новые (без мигания старых).
  const [pendingColumns, setPendingColumns] = useState<BoardColumnSettings | null>(null);
  const columnSettings: BoardColumnSettings = pendingColumns ?? data?.settings ?? DEFAULT_COLUMN_SETTINGS;
  const [revealed, setRevealed] = useState<Set<string>>(() => new Set());

  const call = async (key: string, fn: () => Promise<unknown>, ok?: string) => {
    setBusy(key);
    try {
      await fn();
      if (ok) notify(ok, 'ok');
      await board.reload(true);
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(null);
    }
  };

  const move = (t: AgtxTask, action: string, model?: string) =>
    call(`${t.id}:${action}`, async () => {
      const res = await api<{ route?: RouterDecision | null }>(`/api/p/${project.id}/board/tasks/${encodeURIComponent(t.id)}/move`, {
        json: model === undefined ? { action } : { action, model },
      });
      const route = res && typeof res === 'object' && 'route' in res ? res.route : null;
      if (route?.changed && route.model) notify(tr('board.view.routeChanged', { model: modelName(route.model, models.data), reason: route.reason ?? '' }), 'info');
      else notify(tr('board.view.queuedMove'), 'ok');
    });

  const reroute = (t: AgtxTask) =>
    call(`${t.id}:route`, () => api(`/api/p/${project.id}/board/tasks/${encodeURIComponent(t.id)}/route`, { json: {} }));

  const saveColumns = async (next: Partial<BoardColumnSettings>) => {
    setPendingColumns({ ...columnSettings, ...next });
    await call('columns', () => api(`/api/p/${project.id}/board/settings`, { json: next }));
    setPendingColumns(null);
  };

  const setPriority = (id: string, level: TaskPriority, before: string | null) =>
    call(`${id}:priority`, () => api(`/api/p/${project.id}/board/tasks/${encodeURIComponent(id)}/priority`, { json: { level, before } }));

  // Нажатая заморозка видна сразу (кнопка меняется до ответа); доска с сервера её подтверждает.
  const { isFrozen, freeze } = useFrozenTasks({ project, data, board, setBusy, notify });

  // Бросок на колонку: допустимый переход (запуск агента — через диалог модели), иначе ничего.
  const dropOnColumn = (id: string, column: string) => {
    const t = data?.tasks.find((x) => x.id === id);
    if (!t || t.readonly) return;
    const col = layout.visible.find((v) => v.col.key === column)?.col;
    if (col?.statuses.includes(t.status)) return; // своя колонка: порядок меняется броском на карточку
    const action = columnDropAction(t.status, column, data?.gitPolicy);
    if (!action) {
      notify(tr('board.view.cannotMove', { from: STATUS_LABEL[t.status], to: col?.label ?? column }), 'info');
      return;
    }
    if (isFrozen(t) && (LAUNCHES.has(action) || action === 'move_to_review')) {
      notify(tr('board.view.frozenFirst'), 'info');
      return;
    }
    const label = nativeActions(t.status, data?.gitPolicy).find((a) => a.action === action)?.label ?? action;
    if (data?.models && LAUNCHES.has(action)) setStarting({ task: t, action, label });
    else void move(t, action);
  };
  const drag = useCardDrag(
    (id, target) => void setPriority(id, target.priority ?? 'normal', target.id),
    dropOnColumn,
  );
  // Поиск по номеру («12», «#12») и заголовку.
  const [query, setQuery] = useState('');
  // Задачи Redmine проекта с Redmine — карточками в колонках по этапу (`RedmineBoardCards.tsx`).
  const rb = useRedmineBoard(project, tick, data, query);
  // Раскладка и соседи ↑/↓ — заново только при смене задач, фильтра или настроек: карточки (memo)
  // получают те же объекты и не перерисовываются от посторонних перерисовок доски.
  const layout = useMemo(() => {
    const q = query.trim().toLowerCase();
    const num = /^#?(\d+)$/.exec(q)?.[1];
    const matches = (t: AgtxTask) => {
      if (!q) return true;
      if (num) return String(t.number ?? '') === num;
      return `${t.number ? `#${t.number} ` : ''}${t.title} ${t.description ?? ''}`.toLowerCase().includes(q);
    };
    return layoutColumns((data?.tasks ?? []).filter(cardFilter).filter(matches), columnSettings, revealed, rb.counts);
  }, [data, cardFilter, query, columnSettings, revealed, rb.counts]);
  const neighbours = useMemo(() => new Map(layout.visible.map(({ col, items }) => [col.key, columnNeighbours(items)])), [layout]);
  // Новая карточка появляется, переехавшая в другую колонку или на другое место — плавно едет (fx.ts).
  const boardRef = useRef<HTMLDivElement>(null);
  const places = useMemo(
    () => (data ? new Map(layout.visible.flatMap(({ col, items }) => items.map((t, i) => [t.id, `${col.key}:${i}`] as const))) : null),
    [data, layout],
  );
  useBoardFx(boardRef, places, project.id);
  const compact = columnSettings.compact !== false;
  // Done свёрнута до заголовков, пока не раскрыли (раскрытие — на этом устройстве).
  // Переход по ссылке «#12» из чата: #/p/<проект>/board?task=12 — карточка подсвечивается.
  const { doneOpen, setDoneOpen, focusNumber } = useFocusTask(data);

  // Чат задачи — один на задачу (`TaskChatButton`); нажатие на саму карточку открывает его же.
  const { openTaskChat: openChatOf } = useDesk();
  const chatTarget = (t: AgtxTask) => ({ project: project.id, board: t.id, label: `${t.number ? `#${t.number} · ` : ''}${t.title}` });
  const cardClick = (t: AgtxTask) => (e: ReactMouseEvent) => {
    if (!t.readonly && opensTaskChat(e)) openChatOf(chatTarget(t));
  };

  /** Действия карточки: переходы (как у кнопок), с запуском агента — через диалог модели. */
  const cardActions = (t: AgtxTask) =>
    (t.readonly ? [] : nativeActions(t.status, data?.gitPolicy)).filter(
      (a) => !isFrozen(t) || !(LAUNCHES.has(a.action) || a.action === 'move_to_review'),
    );
  const runAction = (t: AgtxTask, a: { action: string; label: string }) =>
    data?.models && LAUNCHES.has(a.action) && (!t.agent || t.agent === 'claude') ? setStarting({ task: t, action: a.action, label: a.label }) : void move(t, a.action);

  // Карточкам — постоянные обёртки над свежими обработчиками этого рендера (memo карточек не сбивается).
  const handlers = useRef<CardHandlers | null>(null);
  handlers.current = {
    dragProps: drag.props,
    freeze,
    setPriority,
    call,
    move,
    reroute,
    cardClick,
    chatTarget,
    cardActions,
    runAction,
    setStarting,
    setDiffOf,
    setStatsOf,
  };
  const ctx = useMemo<CardCtx>(() => {
    const out: Record<string, unknown> = { project };
    for (const key of Object.keys(handlers.current as CardHandlers) as (keyof CardHandlers)[]) {
      out[key] = (...args: unknown[]) => ((handlers.current as CardHandlers)[key] as (...a: unknown[]) => unknown)(...args);
    }
    return out as unknown as CardCtx;
  }, [project]);

  return (
    <div className="page board-page">
      <header className="page-head">
        <div>
          <h1>{tr('board.view.title', { name: project.name })}</h1>
          <p className="muted">
            {data &&
              `${tr('board.view.summary', { tasks: data.tasks.length + rb.total, working: data.tasks.filter((t) => t.phaseStatus === 'working' && !t.prePlan).length, max: data.maxParallel ?? 3 })}${data.tasks.some((t) => t.prePlan) ? ` + ${tr('board.view.prePlan', { n: data.tasks.filter((t) => t.prePlan).length })}` : ''}${data.tasks.some((t) => t.phaseStatus === 'queued') ? ` · ${tr('board.view.inQueue', { n: data.tasks.filter((t) => t.phaseStatus === 'queued').length })}` : ''} · git: ${data.gitPolicy === 'ask' ? tr('board.view.gitAsk') : 'merge'}`}
          </p>
        </div>
        <div className="board-tools">
          {data && (
            <>
            <input
              className="input small board-search"
              type="search"
              value={query}
              placeholder={tr('board.view.searchPlaceholder')}
              title={tr('board.view.searchTitle')}
              onChange={(e) => setQuery(e.target.value)}
            />
            <button
              className="btn ghost"
              title={tr('board.view.cardViewTitle')}
              onClick={() => void saveColumns({ compact: !compact })}
            >
              {compact ? tr('board.view.detailed') : tr('board.view.compact')}
            </button>
            <button
              className="btn ghost"
              title={tr('board.view.statsTitle')}
              onClick={() => setStatsOf('project')}
            >
              {tr('board.view.stats')}
            </button>
            <ColumnSettingsMenu
              settings={columnSettings}
              onChange={(next) => void saveColumns(next)}
            />
            </>
          )}
          {data?.models && (
            <button
              className="btn ghost board-models-btn"
              onClick={() => setSettings(true)}
              title={tr('board.view.settingsTitle')}
            >
              <Icon name="settings" /> {tr('board.view.agents')} <ModelTag
                id={data.models.defaultModel ?? (data.models.routerOn ? 'auto' : null)}
                info={models.data}
              />
            </button>
          )}
          <button
            className="btn"
            disabled={!data}
            onClick={() => setNewTask(true)}
          >
            <Icon name="plus" /> {tr('board.view.task')}
          </button>
          <button
            className="icon-btn"
            onClick={() => void board.reload(true)}
            title={tr('board.view.reload')}
          >
            <Icon
              name="refresh"
              className={board.loading ? 'spin' : undefined}
            />
          </button>
        </div>
      </header>

      {data?.error && <div className="banner error">{data.error}</div>}
      {board.error && <div className="banner error">{board.error}</div>}


      <RedmineRepoStrip
        board={data}
        extra={rb.on ? rb : undefined}
      />
      <HiddenColumnsBar
        hidden={layout.hidden}
        onShow={(key, manual) =>
          manual
            ? void saveColumns({ hiddenColumns: columnSettings.hiddenColumns.filter((k) => k !== key) })
            : setRevealed((s) => new Set(s).add(key))
        }
      />
      {data && !data.error && data.tasks.length + rb.total === 0 && (
        <div className="board-empty">
          <div>
            <b>{EMPTY.boardTitle}</b>
            <p className="muted small">{EMPTY.boardText}</p>
          </div>
          {onCurator && (
            <button
              className="btn primary"
              onClick={onCurator}
            >
              {EMPTY.boardButton}
            </button>
          )}
        </div>
      )}
      <div
        className="board"
        ref={boardRef}
        style={{ gridTemplateColumns: `repeat(${Math.max(layout.visible.length, 1)}, minmax(220px, 1fr))` }}
      >
        {layout.visible.map(({ col, items }) => {
          return (
            <section
              key={col.key}
              className={`board-col${drag.overCol === col.key ? ' drop-target' : ''}`}
              {...drag.colProps(col.key)}
            >
              <h2 className="board-col-head">
                {col.label} <span className="tgroup-count">{items.length + extraCount(col, rb.counts)}</span>
                <button
                  className="icon-btn board-col-hide"
                  title={tr('board.view.hideColumn')}
                  onClick={() => {
                    setRevealed((s) => {
                      const n = new Set(s);
                      n.delete(col.key);
                      return n;
                    });
                    void saveColumns({ hiddenColumns: [...columnSettings.hiddenColumns.filter((k) => k !== col.key), col.key] });
                  }}
                >
                  <Icon
                    name="x"
                    size={12}
                  />
                </button>
              </h2>
              {items.length + extraCount(col, rb.counts) === 0 && <div className="empty-small">{tr('board.view.empty')}</div>}
              {col.key === 'done' && (items.length > 0 || Boolean(rb.counts.done)) && (
                <button
                  className="link-btn small board-done-toggle"
                  onClick={() => setDoneOpen((o) => !o)}
                >
                  {doneOpen ? tr('board.view.collapse') : tr('board.view.showCards')}
                </button>
              )}
              {col.key === 'done' && !doneOpen
                ? items.map((t) => (
                    <div
                      key={t.id}
                      data-fx-key={t.id}
                      className={`board-done-row${focusNumber !== null && t.number === focusNumber ? ' focused' : ''}`}
                      data-task-number={t.number}
                      title={`${t.title}${t.updatedAt ? ` · ${relativeTime(t.updatedAt)}` : ''}`}
                    >
                      {t.number ? <span className="bc-num">#{t.number}</span> : null}
                      <span className="ellipsis">{t.title}</span>
                    </div>
                  ))
                : items.map((t) => {
                const movable = !t.readonly && t.status !== 'done';
                const nb = movable ? neighbours.get(col.key)?.get(t.id) : undefined;
                const card = {
                  ctx,
                  t,
                  data,
                  rb,
                  models: models.data,
                  progress: progress[t.id],
                  busy,
                  frozen: isFrozen(t),
                  focused: focusNumber !== null && t.number === focusNumber,
                  dragOver: drag.over === t.id,
                  dragging: drag.dragging === t.id,
                  movable,
                  stageChip: col.statuses.length > 1,
                  up: nb?.up ?? null,
                  down: nb?.down ?? null,
                };
                return compact ? (
                  <CompactCard
                    key={t.id}
                    {...card}
                  />
                ) : (
                  <FullCard
                    key={t.id}
                    {...card}
                    selected={t.id === agentId}
                  />
                );
              })}
              <RedmineCards
                rb={rb}
                status={col.statuses}
                collapsed={col.key === 'done' && !doneOpen}
              />
            </section>
          );
        })}
      </div>

      {statsOf === 'project' && (
        <ProjectStatsDialog
          projectId={project.id}
          onClose={() => setStatsOf(null)}
        />
      )}
      {statsOf && statsOf !== 'project' && (
        <TaskStatsDialog
          projectId={project.id}
          task={statsOf}
          onClose={() => setStatsOf(null)}
        />
      )}

      {diffOf && (
        <DiffDialog
          projectId={project.id}
          task={diffOf}
          onClose={() => setDiffOf(null)}
        />
      )}

      {settings && data?.models && (
        <BoardSettingsDialog
          projectId={project.id}
          models={data.models}
          info={models.data}
          onClose={() => setSettings(false)}
          onSaved={() => {
            setSettings(false);
            notify(tr('board.view.settingsSaved'), 'ok');
            void board.reload(true);
          }}
        />
      )}

      {starting && (
        <StartDialog
          projectId={project.id}
          task={starting.task}
          label={starting.label}
          info={models.data}
          routerOn={Boolean(data?.models?.routerOn)}
          onClose={() => setStarting(null)}
          onStart={(model) => {
            const s = starting;
            setStarting(null);
            void move(s.task, s.action, model);
          }}
        />
      )}

      {newTask && (
        <NewTaskDialog
          projectId={project.id}
          info={models.data}
          routerOn={Boolean(data?.models?.routerOn)}
          tasks={data?.tasks ?? []}
          onClose={() => setNewTask(false)}
          onCreated={() => {
            setNewTask(false);
            notify(tr('board.view.taskAdded'), 'ok');
            void board.reload(true);
          }}
        />
      )}
    </div>
  );
}
