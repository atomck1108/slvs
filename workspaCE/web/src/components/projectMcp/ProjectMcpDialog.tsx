import { useEffect, useRef, useState } from 'react';
import type { ProjectMcpList, ScannerStatus, SkillList } from '../../../../shared/types.ts';
import { api, errorText, useApi } from '../../api.ts';
import { ScannerLine } from './verdict.tsx';
import { McpCard } from './McpCard.tsx';
import { SkillCard } from './SkillCard.tsx';
import { ServerRow } from './ServerRow.tsx';
import { AddServer, AddSkill } from './AddForms.tsx';

const ADDED = 'Проверка безопасности идёт — карточка появится выше.';

export function ProjectMcpDialog({
  projectId,
  mcp,
  skills,
  onChanged,
  onClose,
}: {
  projectId: string;
  mcp: ProjectMcpList | null;
  skills: SkillList | null;
  onChanged: () => void;
  onClose: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [error, setError] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [scannerTick, setScannerTick] = useState(0);
  const scanner = useApi<ScannerStatus>('/api/security/scanner', scannerTick);
  const base = `/api/projects/${projectId}`;

  useEffect(() => dialog.current?.showModal(), []);

  const run = async (fn: () => Promise<string | void>) => {
    setBusy(true);
    setError(null);
    setInfo(null);
    try {
      const msg = await fn();
      if (msg) setInfo(msg);
      onChanged();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  /** POST/DELETE на путь проекта; `msg` — что показать после успеха. */
  const call = (path: string, init: { method?: string; json?: unknown }, msg?: string) =>
    run(async () => {
      await api(`${base}${path}`, init);
      return msg;
    });

  return (
    <dialog
      ref={dialog}
      className="dialog mcp-dialog"
      onClose={onClose}
    >
      <h2>MCP и скиллы проекта</h2>
      <p className="muted small">
        Серверы получают только сессии этого проекта (чаты, куратор, агенты задач). Секреты — в {mcp?.keysFile ?? 'keys.env'} и{' '}
        {mcp?.configFile ?? 'файле проекта'} (0600), здесь не показываются. Каждое добавление проверяет SkillSpector;
        инструменты нового сервера спрашивают разрешение, пока вы не отметите их «только чтение».
      </p>
      <ScannerLine
        status={scanner.data}
        busy={busy}
        onInstall={() =>
          run(async () => {
            await api('/api/security/scanner/install', { method: 'POST' });
            setScannerTick((t) => t + 1);
            return 'SkillSpector поставлен.';
          })
        }
      />

      {mcp && mcp.pending.length > 0 && (
        <div className="mcp-kind">
          <div className="mcp-kind-head">
            <b>Ждут решения: MCP</b>
          </div>
          {mcp.pending.map((c) => (
            <McpCard
              key={c.id}
              change={c}
              busy={busy}
              onDecide={(body) => call(`/mcp/pending/${c.id}`, { json: body }, `«${c.name}»: ${body.allow ? 'одобрено' : 'отклонено'}.`)}
            />
          ))}
        </div>
      )}

      {skills && skills.pending.length > 0 && (
        <div className="mcp-kind">
          <div className="mcp-kind-head">
            <b>Ждут решения: скиллы</b>
            <span className="muted small">{skills.git === 'merge' ? 'после одобрения — коммит панели' : 'после одобрения — только diff'}</span>
          </div>
          {skills.pending.map((c) => (
            <SkillCard
              key={c.id}
              change={c}
              busy={busy}
              onDecide={(body) =>
                run(async () => {
                  const r = await api<{ result: { note?: string; patch?: string; branch?: string } }>(`${base}/skills/pending/${c.id}`, { json: body });
                  return r.result.note ?? (r.result.patch ? `Diff: ${r.result.patch}` : `«${c.name}»: готово.`);
                })
              }
            />
          ))}
        </div>
      )}

      <div className="mcp-kind">
        <div className="mcp-kind-head">
          <b>Серверы</b>
          <span>
            <button
              type="button"
              className="btn ghost small"
              disabled={busy}
              onClick={() => call('/mcp/probe', { json: {} })}
            >
              Проверить все
            </button>
          </span>
        </div>
        {mcp && mcp.servers.length === 0 && <div className="small muted">Пока нет. Добавьте ниже или попросите куратора (add_mcp).</div>}
        {mcp?.servers.map((s) => (
          <ServerRow
            key={s.name}
            server={s}
            busy={busy}
            onProbe={() => call('/mcp/probe', { json: { name: s.name } })}
            onRemove={() => call(`/mcp/servers/${encodeURIComponent(s.name)}`, { method: 'DELETE' })}
            onReadonly={(tools) => call('/mcp/readonly', { json: { name: s.name, tools } })}
            onEnv={(values) => call('/mcp/env', { json: { values } }, 'Записано в keys.env.')}
          />
        ))}
      </div>

      <AddServer
        busy={busy}
        onAdd={(body) => call('/mcp/servers', { json: body }, ADDED)}
        onImport={(source) =>
          run(async () => {
            const r = await api<{ imported: { name: string; error?: string }[] }>(`${base}/mcp/import`, { json: { source } });
            return `Карточек: ${r.imported.length}. ${r.imported.filter((i) => i.error).map((i) => `${i.name}: ${i.error}`).join('; ')}`;
          })
        }
      />

      <div className="mcp-kind">
        <div className="mcp-kind-head">
          <b>Скиллы</b>
        </div>
        {skills?.skills.length === 0 && <div className="small muted">В .claude/skills репозиториев проекта скиллов нет.</div>}
        {skills?.skills.map((s) => (
          <div
            key={`${s.repo}/${s.name}`}
            className="mcp-server small"
          >
            <code>{s.name}</code> — {s.description || <span className="muted">без описания</span>}{' '}
            <button
              type="button"
              className="btn ghost small"
              disabled={busy}
              onClick={() => call(`/skills/${encodeURIComponent(s.name)}`, { method: 'DELETE' })}
            >
              Убрать
            </button>
          </div>
        ))}
        <AddSkill
          busy={busy}
          onAdd={(body) => call('/skills', { json: body }, ADDED)}
        />
      </div>

      {error && <div className="banner error">{error}</div>}
      {info && <div className="banner">{info}</div>}
      <div className="dialog-actions">
        <button
          type="button"
          className="btn primary"
          onClick={() => dialog.current?.close()}
        >
          Готово
        </button>
      </div>
    </dialog>
  );
}
