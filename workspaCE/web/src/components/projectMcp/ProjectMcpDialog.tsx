import { useEffect, useRef, useState } from 'react';
import type { ProjectMcpList, ScannerStatus, SkillList } from '../../../../shared/types.ts';
import { api, errorText, useApi } from '../../api.ts';
import { t } from '../../i18n/index.ts';
import { ScannerLine } from './verdict.tsx';
import { McpCard } from './McpCard.tsx';
import { SkillCard } from './SkillCard.tsx';
import { ServerRow } from './ServerRow.tsx';
import { AddServer, AddSkill } from './AddForms.tsx';

const added = () => t('integrations.mcpDialog.added');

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
      <h2>{t('integrations.mcpDialog.title')}</h2>
      <p className="muted small">
        {t('integrations.mcpDialog.intro', { keys: mcp?.keysFile ?? 'keys.env', file: mcp?.configFile ?? t('integrations.mcpDialog.projectFile') })}
      </p>
      <ScannerLine
        status={scanner.data}
        busy={busy}
        onInstall={() =>
          run(async () => {
            await api('/api/security/scanner/install', { method: 'POST' });
            setScannerTick((n) => n + 1);
            return t('integrations.mcpDialog.scannerInstalled');
          })
        }
      />

      {mcp && mcp.pending.length > 0 && (
        <div className="mcp-kind">
          <div className="mcp-kind-head">
            <b>{t('integrations.mcpDialog.pendingMcp')}</b>
          </div>
          {mcp.pending.map((c) => (
            <McpCard
              key={c.id}
              change={c}
              busy={busy}
              onDecide={(body) => call(`/mcp/pending/${c.id}`, { json: body }, t(body.allow ? 'integrations.mcpDialog.approved' : 'integrations.mcpDialog.rejected', { name: c.name }))}
            />
          ))}
        </div>
      )}

      {skills && skills.pending.length > 0 && (
        <div className="mcp-kind">
          <div className="mcp-kind-head">
            <b>{t('integrations.mcpDialog.pendingSkills')}</b>
            <span className="muted small">{skills.git === 'merge' ? t('integrations.mcpDialog.gitMerge') : t('integrations.mcpDialog.gitDiff')}</span>
          </div>
          {skills.pending.map((c) => (
            <SkillCard
              key={c.id}
              change={c}
              busy={busy}
              onDecide={(body) =>
                run(async () => {
                  const r = await api<{ result: { note?: string; patch?: string; branch?: string } }>(`${base}/skills/pending/${c.id}`, { json: body });
                  return r.result.note ?? (r.result.patch ? t('integrations.mcpDialog.diff', { patch: r.result.patch }) : t('integrations.mcpDialog.done', { name: c.name }));
                })
              }
            />
          ))}
        </div>
      )}

      <div className="mcp-kind">
        <div className="mcp-kind-head">
          <b>{t('integrations.mcpDialog.servers')}</b>
          <span>
            <button
              type="button"
              className="btn ghost small"
              disabled={busy}
              onClick={() => call('/mcp/probe', { json: {} })}
            >
              {t('integrations.mcpDialog.checkAll')}
            </button>
          </span>
        </div>
        {mcp && mcp.servers.length === 0 && <div className="small muted">{t('integrations.mcpDialog.noServers')}</div>}
        {mcp?.servers.map((s) => (
          <ServerRow
            key={s.name}
            server={s}
            busy={busy}
            onProbe={() => call('/mcp/probe', { json: { name: s.name } })}
            onRemove={() => call(`/mcp/servers/${encodeURIComponent(s.name)}`, { method: 'DELETE' })}
            onReadonly={(tools) => call('/mcp/readonly', { json: { name: s.name, tools } })}
            onEnv={(values) => call('/mcp/env', { json: { values } }, t('integrations.mcpDialog.envSaved'))}
          />
        ))}
      </div>

      <AddServer
        busy={busy}
        onAdd={(body) => call('/mcp/servers', { json: body }, added())}
        onImport={(source) =>
          run(async () => {
            const r = await api<{ imported: { name: string; error?: string }[] }>(`${base}/mcp/import`, { json: { source } });
            return t('integrations.mcpDialog.imported', { n: r.imported.length, errors: r.imported.filter((i) => i.error).map((i) => `${i.name}: ${i.error}`).join('; ') });
          })
        }
      />

      <div className="mcp-kind">
        <div className="mcp-kind-head">
          <b>{t('integrations.mcpDialog.skills')}</b>
        </div>
        {skills?.skills.length === 0 && <div className="small muted">{t('integrations.mcpDialog.noSkills')}</div>}
        {skills?.skills.map((s) => (
          <div
            key={`${s.repo}/${s.name}`}
            className="mcp-server small"
          >
            <code>{s.name}</code> — {s.description || <span className="muted">{t('integrations.mcpDialog.noDescription')}</span>}{' '}
            <button
              type="button"
              className="btn ghost small"
              disabled={busy}
              onClick={() => call(`/skills/${encodeURIComponent(s.name)}`, { method: 'DELETE' })}
            >
              {t('integrations.mcpCard.remove')}
            </button>
          </div>
        ))}
        <AddSkill
          busy={busy}
          onAdd={(body) => call('/skills', { json: body }, added())}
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
          {t('common.done')}
        </button>
      </div>
    </dialog>
  );
}
