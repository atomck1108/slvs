// Задачи Redmine на доске проекта с Redmine: те же задачи, что на странице задач (`/api/tasks`),
// карточками в колонках по этапу Redmine (`redmineBoard.ts`). Агент сам не запускается: «Взять
// агентом» открывает диалог «На доску» (`ToBoardDialog`), он заводит задачу в Backlog. Задача,
// у которой уже есть своя карточка доски, здесь не повторяется. BoardView подключает это
// несколькими строками; у проектов без Redmine хук ничего не запрашивает и ничего не рисует.
import { useMemo, useState } from 'react';
import type { AgtxStatus, AgtxTask, BoardState, ProjectInfo, TaskSummary } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { redmineBoard, redmineCounts, redmineRepos, type RedmineBoard } from '../redmineBoard.ts';
import { usd } from '../taskCost.ts';
import { ToBoardDialog, useRedmineRepoFilter } from './RedmineBoard.tsx';
import { TaskChatButton, opensTaskChat } from './TaskChatButton.tsx';
import { useDesk } from '../desk.ts';
import { t as tr } from '../i18n/index.ts';
import './RedmineBoardCards.css';

interface CostBrief {
  total: number;
  exact: number;
  unpriced: number;
}

export interface RedmineOnBoard extends RedmineBoard {
  on: boolean;
  counts: Partial<Record<AgtxStatus, number>>;
  /** Задачи Redmine по номеру — для подсказки «#id статус» на своей карточке. */
  byId: Map<number, TaskSummary>;
  costs: Record<string, CostBrief>;
  projectId: string;
}

/** Номер Redmine своей задачи доски: поле задачи или связь карточки с задачей Redmine. */
function linkedIssue(board: BoardState | null | undefined, t: AgtxTask): number | null {
  const card = board && 'cards' in board ? (board as { cards: Record<string, { redmine: number | null }> }).cards[t.id] : undefined;
  return t.redmine ?? card?.redmine ?? null;
}

/** Задачи Redmine для доски: обновляются с тем же `tick`, что доска; траты — одним запросом на всех. */
export function useRedmineBoard(project: ProjectInfo, tick: number, board: BoardState | null | undefined, query: string): RedmineOnBoard {
  const on = project.features.redmine;
  const list = useApi<{ tasks: TaskSummary[] }>(on ? '/api/tasks' : null, tick);
  const repo = useRedmineRepoFilter();
  const tasks = list.data?.tasks;
  const nativeTasks = board?.tasks;
  const linked = useMemo(() => new Set((nativeTasks ?? []).map((t) => linkedIssue(board, t)).filter((n): n is number => n !== null)), [nativeTasks, board]);
  const rb = useMemo(() => redmineBoard(tasks ?? [], linked, repo, query), [tasks, linked, repo, query]);
  const byId = useMemo(() => new Map((tasks ?? []).map((t) => [t.id, t])), [tasks]);
  // Траты — по всем карточкам без фильтров (фильтр и поиск не перезапрашивают), и только когда
  // доска пришла: до неё неизвестно, какие задачи уже на доске своими карточками.
  const keys = useMemo(
    () =>
      board
        ? Object.values(redmineBoard(tasks ?? [], linked, null, '').byStatus)
            .flat()
            .map((t) => t.id)
            .sort((a, b) => a - b)
            .join(',')
        : '',
    [board, tasks, linked],
  );
  const costs = useApi<{ costs: Record<string, CostBrief> }>(on && keys ? `/api/task-cost/batch?keys=${keys}` : null, tick);
  // Тот же объект, пока ничего не сменилось: карточки доски (memo) не перерисовываются зря.
  const costMap = costs.data?.costs;
  return useMemo(
    () => ({ ...rb, on, counts: redmineCounts(rb), byId, costs: costMap ?? {}, projectId: project.id }),
    [rb, on, byId, costMap, project.id],
  );
}

/** Подсказка на своей карточке: «#12348 · В работе» — статус задачи Redmine, из которой она заведена. */
export function RedmineLinkHint({ rb, board, task }: { rb: RedmineOnBoard; board: BoardState | null | undefined; task: AgtxTask }) {
  const id = linkedIssue(board, task);
  const r = id !== null ? rb.byId.get(id) : undefined;
  if (!r?.redmine) return null;
  return (
    <span
      className="rb-hint"
      title={tr('board.redmine.statusTitle')}
    >
      #{r.id} · {r.redmine.status.name}
    </span>
  );
}

/** Карточки Redmine колонки (после своих). `collapsed` — Done свёрнута до заголовков. */
export function RedmineCards({ rb, status, collapsed }: { rb: RedmineOnBoard; status: AgtxStatus[]; collapsed: boolean }) {
  const [taking, setTaking] = useState<number | null>(null);
  const items = status.flatMap((s) => rb.byStatus[s] ?? []);
  if (items.length === 0) return null;
  const canTake = rb.on;
  // Нажатие на карточку — чат этой задачи справа (один на задачу: тот же, что во вкладке «Задачи»).
  const { openTaskChat } = useDesk();
  const open = (t: TaskSummary) => openTaskChat({ project: rb.projectId, redmine: t.id, label: `#${t.id} · ${t.title}` });
  return (
    <>
      {items.map((t) =>
        collapsed ? (
          <div
            key={`rm-${t.id}`}
            data-redmine={t.id}
            className="board-done-row rb-row"
            title={`${t.title} · ${t.redmine?.status.name ?? ''}`}
            onClick={(e) => opensTaskChat(e) && open(t)}
          >
            <span className="chip tiny rb-src">Redmine</span>
            <span className="bc-num">#{t.id}</span>
            <span className="ellipsis">{t.title}</span>
          </div>
        ) : (
          <RedmineCard
            key={`rm-${t.id}`}
            t={t}
            cost={rb.costs[String(t.id)]}
            projectId={rb.projectId}
            canTake={canTake}
            onOpen={() => open(t)}
            onTake={() => setTaking(t.id)}
          />
        ),
      )}
      {taking !== null && (
        <ToBoardDialog
          taskId={taking}
          projectId={rb.projectId}
          onClose={() => setTaking(null)}
        />
      )}
    </>
  );
}

function RedmineCard({
  t,
  cost,
  projectId,
  canTake,
  onOpen,
  onTake,
}: {
  t: TaskSummary;
  cost: CostBrief | undefined;
  projectId: string;
  canTake: boolean;
  onOpen: () => void;
  onTake: () => void;
}) {
  const repos = redmineRepos(t);
  const pct = t.readiness.percent;
  return (
    <article
      className="board-card compact rb-card"
      data-redmine={t.id}
      tabIndex={0}
      title={tr('board.list.openChat')}
      onClick={(e) => {
        if (opensTaskChat(e)) onOpen();
      }}
      onKeyDown={(e) => {
        if (e.key === 'Enter' && e.target === e.currentTarget) onOpen();
      }}
    >
      <div className="bc-head">
        <span className="chip tiny rb-src">Redmine</span>
        <strong
          className="board-card-title bc-title"
          title={t.title}
        >
          <a
            className="bc-num"
            href={`#/p/${projectId}/tasks/${t.id}`}
            title={tr('board.redmine.pageTitle')}
          >
            #{t.id}
          </a>{' '}
          {t.title}
        </strong>
      </div>
      <div className="bc-meta">
        {t.redmine && <span className="rb-status">{t.redmine.status.name}</span>}
        {repos.map((r) => (
          <span
            key={r}
            className="chip tiny accent"
            title={tr('board.redmine.repo')}
          >
            {r}
          </span>
        ))}
        {cost && cost.total > 0 && (
          <span
            className="rb-cost"
            title={`${tr('board.redmine.costTitle', { kind: cost.exact >= cost.total - 1e-9 ? tr('board.redmine.exact') : tr('board.redmine.estimated') })}${cost.unpriced ? ` · ${tr('board.redmine.unpriced', { n: cost.unpriced })}` : ''}`}
          >
            {usd(cost.total)}
          </span>
        )}
      </div>
      <div
        className="rb-progress"
        title={`${tr('board.redmine.readiness', { pct })}${t.readiness.next ? ` · ${tr('board.redmine.next', { text: t.readiness.next })}` : ''}`}
      >
        <span className="rb-bar">
          <span style={{ transform: `scaleX(${Math.min(100, Math.max(0, pct)) / 100})` }} />
        </span>
        <span className="rb-pct">{pct}%</span>
      </div>
      <div className="bc-actions">
        {canTake && (
          <button
            className="btn small"
            title={tr('board.redmine.takeTitle')}
            onClick={onTake}
          >
            {tr('board.redmine.take')}
          </button>
        )}
        <TaskChatButton target={{ project: projectId, redmine: t.id, label: `#${t.id} · ${t.title}` }} />
      </div>
    </article>
  );
}
