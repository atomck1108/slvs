import { useState } from 'react';
import type { ProjectMcpList, SessionState } from '../../../../shared/types.ts';
import { api, errorText, useApi } from '../../api.ts';
import { t } from '../../i18n/index.ts';
import { useMcpTick } from './useMcpTick.ts';

/** Сессия старше последнего изменения MCP проекта: полоса «перезапустить» (тот же разговор, `--resume`); во время хода кнопка ждёт его конца. */
export function McpRestartBar({ projectId, state, onRestarted }: { projectId: string; state: SessionState | null; onRestarted: (id: string) => void }) {
  const [tick] = useMcpTick(projectId);
  const mcp = useApi<ProjectMcpList>(`/api/projects/${projectId}/mcp`, tick);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const changed = mcp.data?.changedAt;
  // Куратора панель перезапускает сама в конце хода (`effort_turn_end`), кнопка ему не нужна.
  if (!state || !changed || state.coordinator || state.status === 'closed' || state.status === 'error' || state.createdAt >= changed) return null;
  return (
    <div className="banner">
      {t('integrations.mcpRestart.changed')}{' '}
      <button
        type="button"
        className="btn ghost small"
        disabled={busy || state.status === 'running'}
        onClick={() => {
          setBusy(true);
          setError(null);
          void api<SessionState>(`/api/claude/sessions/${state.id}/restart`, { method: 'POST' })
            .then((s) => onRestarted(s.id))
            .catch((e: unknown) => setError(errorText(e)))
            .finally(() => setBusy(false));
        }}
      >
        {t('integrations.mcpRestart.restart')}
      </button>
      {error && <span className="muted"> {error}</span>}
    </div>
  );
}
