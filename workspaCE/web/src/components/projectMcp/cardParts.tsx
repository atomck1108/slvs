import type { ReactNode } from 'react';
import { t } from '../../i18n/index.ts';

/** Поля «<имя> → keys.env» для переменных, которых не хватает серверу. */
export function EnvFields({ names, values, onChange }: { names: string[]; values: Record<string, string>; onChange: (name: string, value: string) => void }) {
  return (
    <>
      {names.map((n) => (
        <label
          key={n}
          className="mcp-field"
        >
          <code>{n}</code> → keys.env:{' '}
          <input
            type="password"
            autoComplete="off"
            value={values[n] ?? ''}
            onChange={(e) => onChange(n, e.target.value)}
          />
        </label>
      ))}
    </>
  );
}

export function Warnings({ items }: { items: string[] }) {
  return (
    <>
      {items.map((w) => (
        <div
          key={w}
          className="banner error"
        >
          {w}
        </div>
      ))}
    </>
  );
}

/** Низ карточки решения: причина (если проверка блокирует) и кнопки «Отклонить» / «Одобрить». */
export function DecisionFooter({
  busy,
  block,
  scanning,
  reason,
  onReason,
  onReject,
  onApprove,
}: {
  busy: boolean;
  block: boolean;
  scanning: boolean;
  reason: string;
  onReason: (v: string) => void;
  onReject: () => void;
  onApprove: () => void;
}): ReactNode {
  return (
    <>
      {block && (
        <label className="mcp-field">
          {t('integrations.mcpParts.overrideReason')}{' '}
          <input
            value={reason}
            onChange={(e) => onReason(e.target.value)}
          />
        </label>
      )}
      <div className="dialog-actions">
        <button
          type="button"
          className="btn ghost small"
          disabled={busy}
          onClick={onReject}
        >
          {t('integrations.mcpParts.reject')}
        </button>
        <button
          type="button"
          className={`btn small ${block ? 'danger' : 'primary'}`}
          disabled={busy || scanning || (block && !reason.trim())}
          onClick={onApprove}
        >
          {scanning ? t('integrations.mcpParts.scanning') : t('integrations.mcpParts.approve')}
        </button>
      </div>
    </>
  );
}
