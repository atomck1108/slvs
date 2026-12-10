import type { StoredSession } from '../../../../shared/types.ts';
import { relativeTime } from '../../format.ts';
import { Icon } from '../Icon.tsx';
import { useAgentName } from '../../agent.ts';
import { EMPTY } from '../../onboardingText.ts';
import { t, useLang } from '../../i18n/index.ts';

export function EmptyState({
  taskLabel,
  cwd,
  curator,
  stored,
  onResume,
  onDelete,
  onManage,
}: {
  taskLabel: string | null;
  cwd: string | null;
  /** Чат проекта со своей доской — куратор. */
  curator?: boolean;
  stored: StoredSession[];
  onResume: (id: string) => void;
  onDelete: (s: StoredSession) => void;
  onManage: () => void;
}) {
  useLang();
  const agent = useAgentName();
  return (
    <div className="claude-empty">
      <h3>{curator ? t('chat.empty.curator') : taskLabel ? t('chat.empty.task', { agent, task: taskLabel }) : t('chat.empty.general', { agent })}</h3>
      {curator && (
        <p className="small">
          {t('chat.empty.curatorHint')}
        </p>
      )}
      {curator && (
        <div className="claude-examples small">
          <div className="label">{EMPTY.curatorExamplesTitle}</div>
          <ul>
            {EMPTY.curatorExamples.map((ex) => (
              <li key={ex}>{ex}</li>
            ))}
          </ul>
        </div>
      )}
      <p className="muted small">
        {agent === 'Claude' ? '' : `${t('chat.empty.insideClaude', { agent })} `}
        {cwd ? t('chat.empty.sameWithCwd', { cwd }) : t('chat.empty.same')} {t('chat.empty.permissions')}
      </p>
      {stored.length > 0 && (
        <div className="resume-list">
          <div className="label">{t('chat.bars.continueChat')}</div>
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
                title={t('chat.empty.deleteTitle')}
                aria-label={t('chat.empty.deleteLabel')}
              >
                <Icon name="trash" />
              </button>
            </div>
          ))}
          <button
            className="btn ghost small resume-all"
            onClick={onManage}
          >
            {t('chat.empty.allChats')}{stored.length > 5 ? ` · ${stored.length}` : ''}…
          </button>
        </div>
      )}
    </div>
  );
}
