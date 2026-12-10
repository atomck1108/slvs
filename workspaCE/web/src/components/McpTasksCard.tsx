import { useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { fmtNumber, t, tMap } from '../i18n/index.ts';

/**
 * «MCP задачам»: сколько токенов описаний инструментов каждый MCP-сервер добавляет в каждый запрос,
 * и подключать ли агентам задач только нужные (`mcpPerTask`), с флагом «всегда» у сервера.
 * Сервер: `board/mcp_pick.rs`. Действует с запуска следующей задачи, без перезапуска панели.
 */

interface McpServerCost {
  name: string;
  group: 'prod' | 'project' | 'web';
  kind: string;
  tokens: number | null;
  measured: boolean;
  tools: number | null;
  measuredAt: string | null;
  always: boolean;
  redmine: boolean;
}

interface McpTasksView {
  mode: 'auto' | 'all';
  board: { name: string; tokens: number };
  servers: McpServerCost[];
  total: number;
}

const GROUP: Record<McpServerCost['group'], string> = tMap({ prod: 'integrations.mcpTasks.groupProd', project: 'integrations.mcpTasks.groupProject', web: 'integrations.mcpTasks.groupWeb' });

export function tokensLabel(s: Pick<McpServerCost, 'tokens' | 'measured'>): string {
  if (s.tokens == null) return t('integrations.mcpTasks.notMeasured');
  return t('integrations.mcpTasks.tokensPerRequest', { n: `${s.measured ? '~' : '≈'}${fmtNumber(s.tokens)}` });
}

export function McpTasksCard({ project, onSaved }: { project: ProjectSettings; onSaved: (i: SettingsInfo) => void }) {
  const url = `/api/p/${project.id}/mcp-tasks`;
  const view = useApi<McpTasksView>(url);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const v = view.data;

  const save = async (patch: Record<string, unknown>) => {
    setBusy(true);
    setNote(null);
    try {
      onSaved(await api<SettingsInfo>(`/api/settings/projects/${project.id}`, { method: 'PUT', json: { name: project.name, ...patch } }));
      await view.reload();
      setNote(t('integrations.mcpTasks.saved'));
    } catch (e) {
      setNote(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const measure = async () => {
    setBusy(true);
    setNote(null);
    try {
      await api(`${url}/measure`, { method: 'POST' });
      await view.reload();
    } catch (e) {
      setNote(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const toggleAlways = (name: string, on: boolean) => {
    const always = (v?.servers ?? []).filter((s) => (s.name === name ? on : s.always)).map((s) => s.name);
    void save({ mcpAlways: always.length ? always : null });
  };

  return (
    <section className="card mcp-tasks">
      <div className="card-title">{t('integrations.mcpTasks.title')}</div>
      <p className="muted small">
        {t('integrations.mcpTasks.intro')}
      </p>
      <label className="field">
        <span>{t('integrations.mcpTasks.serversLabel')}</span>
        <select
          value={v?.mode ?? 'all'}
          disabled={busy || !v}
          onChange={(e) => void save({ mcpPerTask: e.target.value })}
        >
          <option value="auto">{t('integrations.mcpTasks.optAuto')}</option>
          <option value="all">{t('integrations.mcpTasks.optAll')}</option>
        </select>
      </label>
      {view.error && !v && <p className="muted small">{t('integrations.accounts.notConnected')}</p>}
      {v && (
        <ul className="mcp-cost-list">
          <li>
            <span className="mcp-cost-name">
              {v.board.name} <small className="muted">{t('integrations.mcpTasks.boardAlways')}</small>
            </span>
            <span className="mcp-cost-tokens">{tokensLabel({ tokens: v.board.tokens, measured: true })}</span>
          </li>
          {v.servers.map((s) => (
            <li key={s.name}>
              <span className="mcp-cost-name">
                {s.name} <small className="muted">{GROUP[s.group]}</small>
              </span>
              <span className={`mcp-cost-tokens${s.tokens == null ? ' muted' : ''}`}>{tokensLabel(s)}</span>
              <label className="mcp-cost-always">
                <input
                  type="checkbox"
                  checked={s.always || s.redmine}
                  disabled={busy || s.redmine}
                  onChange={(e) => toggleAlways(s.name, e.target.checked)}
                />
                {t('integrations.mcpTasks.always')}
              </label>
            </li>
          ))}
          {v.servers.length === 0 && <li className="muted small">{t('integrations.mcpTasks.onlyBoard')}</li>}
        </ul>
      )}
      {v && (
        <div className="settings-inline">
          <span className="small">
            {t('integrations.mcpTasks.totals', { all: fmtNumber(v.total + v.board.tokens), min: fmtNumber(v.board.tokens) })}
          </span>
        </div>
      )}
      <div className="settings-inline">
        <button
          type="button"
          className="btn ghost small"
          disabled={busy || !v || v.servers.every((s) => s.group === 'web')}
          onClick={() => void measure()}
        >
          {busy ? t('integrations.mcpTasks.measuring') : t('integrations.mcpTasks.measure')}
        </button>
        <span className="small muted">{note ?? t('integrations.mcpTasks.legend')}</span>
      </div>
    </section>
  );
}

interface WarmStatus {
  reflink: boolean | null;
  cacheDir: string;
  packageCaches: { var: string; manager: string; owner: boolean; path: string | null }[];
}

/** Строка «Тёплой сборки»: умеет ли диск кэша reflink и общие кэши пакетов. */
export function WarmStatusLine({ projectId }: { projectId: string }) {
  const s = useApi<WarmStatus>(`/api/p/${projectId}/warm-status`).data;
  if (!s) return null;
  const reflink = s.reflink == null ? t('integrations.warm.unchecked') : s.reflink ? t('integrations.warm.reflinkYes') : t('integrations.warm.reflinkNo');
  return (
    <div className="warm-status small">
      <div>
        <span className={s.reflink ? 'warm-ok' : 'muted'}>{reflink}</span> <small className="muted">({s.cacheDir})</small>
      </div>
      {s.packageCaches.length > 0 && (
        <div className="muted">
          {t('integrations.warm.caches')}{' '}
          {s.packageCaches.map((c) => `${c.var}${c.owner ? t('integrations.warm.ownerSet') : ''} → ${c.path ?? t('integrations.warm.managerNotFound')}`).join(' · ')}
        </div>
      )}
    </div>
  );
}
