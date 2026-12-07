import { useState } from 'react';
import type { ProjectMcpServer } from '../../../../shared/types.ts';
import { EnvFields } from './cardParts.tsx';

const STATUS: Record<ProjectMcpServer['status'], string> = {
  ok: 'запускается',
  error: 'не запускается',
  unknown: 'не проверен',
  needs_env: 'нет переменных',
};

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
      <code>{s.name}</code> · {s.transport} · {s.managed ? 'из импорта Bothub (окно MCP Bothub)' : STATUS[s.status]}
      {s.tools != null && ` · инструментов: ${s.tools}`}
      {s.command && <div className="muted">Программа: {s.command} {s.args.join(' ')}</div>}
      {s.url && <div className="muted">Адрес: {s.url}</div>}
      {s.env.length > 0 && <div className="muted">env: {s.env.map((v) => `${v.name}=${v.value}`).join(' ')}</div>}
      {s.note && <div className="muted">{s.note}</div>}
      {s.probeError && <div>Ошибка: {s.probeError}</div>}
      {s.probeStderr && <pre className="mcp-stderr">{s.probeStderr}</pre>}
      {s.overrideReason && <div className="muted">Одобрен вопреки проверке: {s.overrideReason}</div>}
      {s.proposedReadonly.length > 0 && <div className="muted">Куратор предлагает «только чтение»: {s.proposedReadonly.join(', ')}</div>}
      {!s.managed && tools.length > 0 && (
        <div className="mcp-tools">
          Только чтение:{' '}
          {tools.map((t) => (
            <label key={t}>
              <input
                type="checkbox"
                disabled={busy}
                checked={s.readonlyTools.includes(t)}
                onChange={(e) => onReadonly(e.target.checked ? [...s.readonlyTools, t] : s.readonlyTools.filter((x) => x !== t))}
              />{' '}
              {t}{' '}
            </label>
          ))}
        </div>
      )}
      {s.managed && s.readonlyTools.length > 0 && <div className="muted">Без карточки: {s.readonlyTools.join(', ')}</div>}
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
              Сохранить переменные
            </button>
          )}
          <button
            type="button"
            className="btn ghost small"
            disabled={busy}
            onClick={onProbe}
          >
            Проверить
          </button>
          <button
            type="button"
            className="btn ghost small"
            disabled={busy}
            onClick={onRemove}
          >
            Убрать
          </button>
        </div>
      )}
    </div>
  );
}
