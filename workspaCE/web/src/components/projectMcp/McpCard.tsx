import { useState } from 'react';
import type { ProjectMcpChange } from '../../../../shared/types.ts';
import { t } from '../../i18n/index.ts';
import { VerdictView } from './verdict.tsx';
import { blocking, parseTools } from './mcpLogic.ts';
import { DecisionFooter, EnvFields, Warnings } from './cardParts.tsx';

export type McpDecision = { allow: boolean; env?: Record<string, string>; overrideReason?: string; readonlyTools?: string[]; reason?: string };

export function McpCard({ change, busy, onDecide }: { change: ProjectMcpChange; busy: boolean; onDecide: (b: McpDecision) => void }) {
  const [env, setEnv] = useState<Record<string, string>>({});
  const [reason, setReason] = useState('');
  const [readonly, setReadonly] = useState(change.readonlyTools.join(', '));
  return (
    <div className="mcp-server small mcp-card">
      <div>
        <b>
          {change.op === 'add' ? t('integrations.mcpCard.add') : change.op === 'update' ? t('common.edit') : t('integrations.mcpCard.remove')} <code>{change.name}</code>
        </b>{' '}
        <span className="muted">
          · {change.by === 'curator' ? t('integrations.mcpCard.curator') : t('integrations.mcpCard.you')}
          {change.source && ` · ${change.source}`}
        </span>
      </div>
      {change.note && <div>{change.note}</div>}
      {change.definition && <pre className="mcp-stderr">{JSON.stringify(change.definition, null, 2)}</pre>}
      <Warnings items={change.warnings} />
      <VerdictView v={change.scan} />
      {change.op !== 'remove' && (
        <label className="mcp-field">
          {t('integrations.mcpCard.readOnly')}{' '}
          <input
            value={readonly}
            onChange={(e) => setReadonly(e.target.value)}
            placeholder={t('integrations.mcpCard.toolsPlaceholder')}
          />
        </label>
      )}
      <EnvFields
        names={change.missingEnv}
        values={env}
        onChange={(n, v) => setEnv((p) => ({ ...p, [n]: v }))}
      />
      <DecisionFooter
        busy={busy}
        block={blocking(change.scan)}
        scanning={change.scan?.status === 'running'}
        reason={reason}
        onReason={setReason}
        onReject={() => onDecide({ allow: false })}
        onApprove={() => onDecide({ allow: true, env, overrideReason: reason.trim() || undefined, readonlyTools: parseTools(readonly) })}
      />
    </div>
  );
}
