import { useState } from 'react';
import type { ProjectMcpServer } from '../../../../shared/types.ts';
import { t, tMap } from '../../i18n/index.ts';
import { EnvFields } from './cardParts.tsx';

const STATUS: Record<ProjectMcpServer['status'], string> = tMap({
  ok: 'integrations.mcpRow.status.ok',
  error: 'integrations.mcpRow.status.error',
  unknown: 'integrations.mcpRow.status.unknown',
  needs_env: 'integrations.mcpRow.status.needsEnv',
});

export function ServerRow({
  server: s,
  busy,
  onProbe,
  onRemove,
  onReadonly,
  onEnv,
}: {
  server: ProjectMcpServer;
  busy: boolean;
  onProbe: () => void;
  onRemove: () => void;
  onReadonly: (tools: string[]) => void;
  onEnv: (values: Record<string, string>) => void;
}) {
  const [env, setEnv] = useState<Record<string, string>>({});
  const tools = s.toolNames.length ? s.toolNames : s.readonlyTools;
  return (
    <div className="mcp-server small">
      <span className={`source ${s.status === 'ok' ? 'ok' : s.status === 'unknown' ? 'unknown' : 'bad'}`}>
        <span className="source-dot" />
      </span>{' '}
      <code>{s.name}</code> · {s.transport} · {s.managed ? t('integrations.mcpRow.managed') : STATUS[s.status]}
      {s.tools != null && t('integrations.prodMcp.toolsCount', { n: s.tools })}
      {s.command && <div className="muted">{t('integrations.prodMcp.program', { command: `${s.command} ${s.args.join(' ')}` })}</div>}
      {s.url && <div className="muted">{t('integrations.mcpRow.address', { url: s.url })}</div>}
      {s.env.length > 0 && <div className="muted">env: {s.env.map((v) => `${v.name}=${v.value}`).join(' ')}</div>}
      {s.note && <div className="muted">{s.note}</div>}
      {s.probeError && <div>{t('common.errorWith', { error: s.probeError })}</div>}
      {s.probeStderr && <pre className="mcp-stderr">{s.probeStderr}</pre>}
      {s.overrideReason && <div className="muted">{t('integrations.mcpRow.overridden', { reason: s.overrideReason })}</div>}
      {s.proposedReadonly.length > 0 && <div className="muted">{t('integrations.mcpRow.proposed', { names: s.proposedReadonly.join(', ') })}</div>}
      {!s.managed && tools.length > 0 && (
        <div className="mcp-tools">
          {t('integrations.mcpRow.readOnly')}{' '}
          {tools.map((tool) => (
            <label key={tool}>
              <input
                type="checkbox"
                disabled={busy}
                checked={s.readonlyTools.includes(tool)}
                onChange={(e) => onReadonly(e.target.checked ? [...s.readonlyTools, tool] : s.readonlyTools.filter((x) => x !== tool))}
              />{' '}
              {tool}{' '}
            </label>
          ))}
        </div>
      )}
      {s.managed && s.readonlyTools.length > 0 && <div className="muted">{t('integrations.mcpRow.noCard', { names: s.readonlyTools.join(', ') })}</div>}
      <EnvFields
        names={s.missingEnv}
        values={env}
        onChange={(n, v) => setEnv((p) => ({ ...p, [n]: v }))}
      />
      {!s.managed && (
        <div>
          {s.missingEnv.length > 0 && (
            <button
              type="button"
              className="btn ghost small"
              disabled={busy}
              onClick={() => onEnv(env)}
            >
              {t('integrations.mcpRow.saveEnv')}
            </button>
          )}
          <button
            type="button"
            className="btn ghost small"
            disabled={busy}
            onClick={onProbe}
          >
            {t('integrations.accounts.test')}
          </button>
          <button
            type="button"
            className="btn ghost small"
            disabled={busy}
            onClick={onRemove}
          >
            {t('integrations.mcpCard.remove')}
          </button>
        </div>
      )}
    </div>
  );
}
