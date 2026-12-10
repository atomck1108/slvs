import { useState } from 'react';
import type { ProjectMcpList, SkillList } from '../../../../shared/types.ts';
import { useApi } from '../../api.ts';
import { ProjectMcpDialog } from './ProjectMcpDialog.tsx';
import { buttonTone } from './mcpLogic.ts';
import { t } from '../../i18n/index.ts';
import { useMcpTick } from './useMcpTick.ts';

/**
 * Кнопка «MCP» в шапке проекта: свои MCP-серверы и скиллы проекта, карточки куратора с проверкой
 * SkillSpector, добавление, импорт из Cursor/Claude (только Rust-сервер).
 */
export function ProjectMcpButton({ projectId }: { projectId: string }) {
  const [tick, bump] = useMcpTick(projectId);
  const mcp = useApi<ProjectMcpList>(`/api/projects/${projectId}/mcp`, tick);
  const skills = useApi<SkillList>(`/api/projects/${projectId}/skills`, tick);
  const [open, setOpen] = useState(false);
  if (!mcp.data && mcp.error) return null;
  const pending = (mcp.data?.pending.length ?? 0) + (skills.data?.pending.length ?? 0);
  return (
    <>
      <button
        type="button"
        className={`source source-btn ${buttonTone(pending, mcp.data?.servers.map((s) => s.status))}`}
        title={pending ? t('integrations.mcpButton.pending', { n: pending }) : t('integrations.mcpButton.servers', { n: mcp.data?.servers.length ?? 0 })}
        onClick={() => setOpen(true)}
      >
        <span className="source-dot" />
        <span className="hide-md">MCP{pending ? ` · ${pending}` : ''}</span>
      </button>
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
