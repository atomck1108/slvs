import { useState } from 'react';
import type { SkillChange } from '../../../../shared/types.ts';
import { t } from '../../i18n/index.ts';
import { VerdictView } from './verdict.tsx';
import { blocking, skillSourceText } from './mcpLogic.ts';
import { DecisionFooter, Warnings } from './cardParts.tsx';

export function SkillCard({ change, busy, onDecide }: { change: SkillChange; busy: boolean; onDecide: (b: { allow: boolean; overrideReason?: string }) => void }) {
  const [reason, setReason] = useState('');
  return (
    <div className="mcp-server small mcp-card">
      <div>
        <b>
          {t(change.op === 'add' ? 'integrations.skillCard.add' : change.op === 'update' ? 'integrations.skillCard.update' : 'integrations.skillCard.remove')} <code>{change.name}</code>
        </b>{' '}
        <span className="muted">· {change.by === 'curator' ? t('integrations.mcpCard.curator') : t('integrations.mcpCard.you')}</span>
      </div>
      {change.description && <div>{change.description}</div>}
      {change.op !== 'remove' && (
        <div className="muted">
          {t('integrations.skillCard.source', { source: skillSourceText(change.source), license: change.license ?? t('integrations.skillCard.licenseNone'), files: change.files.length })}
        </div>
      )}
      <div className="muted">{t('integrations.skillCard.repo', { repo: change.repo })}</div>
      <Warnings items={change.warnings} />
      <VerdictView v={change.scan} />
      <DecisionFooter
        busy={busy}
        block={blocking(change.scan)}
        scanning={change.scan?.status === 'running'}
        reason={reason}
        onReason={setReason}
        onReject={() => onDecide({ allow: false })}
        onApprove={() => onDecide({ allow: true, overrideReason: reason.trim() || undefined })}
      />
    </div>
  );
}
