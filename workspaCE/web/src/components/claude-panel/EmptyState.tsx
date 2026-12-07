import type { StoredSession } from '../../../../shared/types.ts';
import { relativeTime } from '../../format.ts';
import type { QuickAction } from '../../prompts.ts';
import { Icon } from '../Icon.tsx';
import { useAgentName } from '../../agent.ts';

export function EmptyState({
  taskLabel,
  cwd,
  actions,
  curator,
  stored,
  starting,
  onAction,
  onResume,
  onDelete,
  onManage,
}: {
  taskLabel: string | null;
  cwd: string | null;
  actions: QuickAction[];
  /** Чат проекта со своей доской — куратор. */
  curator?: boolean;
  stored: StoredSession[];
  starting: boolean;
  onAction: (a: QuickAction) => void;
  onResume: (id: string) => void;
  onDelete: (s: StoredSession) => void;
  onManage: () => void;
}) {
  const agent = useAgentName();
  return (
    <div className="claude-empty">
      <h3>{curator ? 'Куратор проекта' : taskLabel ? `${agent} по задаче ${taskLabel}` : `Общий чат с ${agent}`}</h3>
      {curator && (
        <p className="small">
          Один чат на проект. Напишите внизу, что сделать: куратор сделает мелкое сам, а крупное разложит по задачам доски и
          будет пересказывать итоги. Файлы прикладываются скрепкой.
        </p>
      )}
      <p className="muted small">
        {agent === 'Claude' ? '' : `Модель ${agent} работает внутри Claude Code. `}Это тот же Claude Code{cwd ? `: рабочая папка ${cwd}` : ''}, та же память, CLAUDE.md, навыки харнеса и MCP.
        Действия с файлами и командами спрашивают разрешения здесь, в панели.
      </p>
      <div className="qa-grid">
        {actions.map((a) => (
          <button
            key={a.key}
            className="qa-card"
            disabled={starting}
            onClick={() => onAction(a)}
          >
            <strong>{a.label}</strong>
            <span>{a.hint}</span>
          </button>
        ))}
      </div>
      {stored.length > 0 && (
        <div className="resume-list">
          <div className="label">Продолжить разговор</div>
          {stored.slice(0, 5).map((s) => (
            <div
              key={s.sdkSessionId}
              className="resume-row"
            >
              <button
                className="resume-item"
                onClick={() => onResume(s.sdkSessionId)}
              >
                <Icon name="history" />
                <span className="ellipsis">{s.title}</span>
                <span className="muted small">{relativeTime(s.lastActiveAt)}</span>
              </button>
              <button
                className="icon-btn resume-trash"
                onClick={() => onDelete(s)}
                title="Удалить этот чат"
                aria-label="Удалить чат"
              >
                <Icon name="trash" />
              </button>
            </div>
          ))}
          <button
            className="btn ghost small resume-all"
            onClick={onManage}
          >
            Все чаты{stored.length > 5 ? ` · ${stored.length}` : ''}…
          </button>
        </div>
      )}
    </div>
  );
}
