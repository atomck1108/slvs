import { useState } from 'react';
import type { ProjectMcpList, SkillList } from '../../../../shared/types.ts';
import { useApi } from '../../api.ts';
import { t } from '../../i18n/index.ts';
import { ProjectMcpDialog } from './ProjectMcpDialog.tsx';
import { useMcpTick } from './useMcpTick.ts';

/** MCP и скиллы, ждущие одобрения (обычно предложил куратор): плашка над полем ввода, кнопка открывает карточки. */
export function McpPendingBar({ projectId }: { projectId: string }) {
  const [tick, bump] = useMcpTick(projectId);
  const mcp = useApi<ProjectMcpList>(`/api/projects/${projectId}/mcp`, tick);
  const skills = useApi<SkillList>(`/api/projects/${projectId}/skills`, tick);
  const [open, setOpen] = useState(false);
  const items = [
    ...(mcp.data?.pending ?? []).map((c) => `MCP ${c.name}`),
    ...(skills.data?.pending ?? []).map((c) => t('integrations.mcpPending.skill', { name: c.name })),
  ];
  if (!items.length && !open) return null;
  return (
    <>
      {items.length > 0 && (
        <div
          className="banner warn mcp-pending-bar"
          role="status"
        >
          <span>{t('integrations.mcpPending.bar', { items: items.join(', ') })}</span>
          <button
            type="button"
            className="btn small primary"
            onClick={() => setOpen(true)}
          >
            {t('integrations.mcpPending.review')}
          </button>
        </div>
      )}
      {open && (
        <ProjectMcpDialog
          projectId={projectId}
          mcp={mcp.data}
          skills={skills.data}
          onChanged={bump}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}
