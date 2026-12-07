import { useState } from 'react';
import type { SkillChange } from '../../../../shared/types.ts';
import { VerdictView } from './verdict.tsx';
import { blocking, skillSourceText } from './mcpLogic.ts';
import { DecisionFooter, Warnings } from './cardParts.tsx';

export function SkillCard({ change, busy, onDecide }: { change: SkillChange; busy: boolean; onDecide: (b: { allow: boolean; overrideReason?: string }) => void }) {
  const [reason, setReason] = useState('');
  return (
    <div className="mcp-server small mcp-card">
      <div>
        <b>
          {change.op === 'add' ? 'Добавить' : change.op === 'update' ? 'Обновить' : 'Убрать'} скилл <code>{change.name}</code>
        </b>{' '}
        <span className="muted">· {change.by === 'curator' ? 'куратор' : 'вы'}</span>
      </div>
      {change.description && <div>{change.description}</div>}
      {change.op !== 'remove' && (
        <div className="muted">
          Источник: {skillSourceText(change.source)} · лицензия: {change.license ?? 'не найдена'} · файлов: {change.files.length}
        </div>
      )}
      <div className="muted">Репозиторий: {change.repo}</div>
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
