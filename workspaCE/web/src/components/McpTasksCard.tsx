import { useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';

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

const GROUP: Record<McpServerCost['group'], string> = { prod: 'прод', project: 'проект', web: 'интернет' };

export function tokensLabel(s: Pick<McpServerCost, 'tokens' | 'measured'>): string {
  if (s.tokens == null) return 'не измерено';
  return `${s.measured ? '~' : '≈'}${s.tokens.toLocaleString('ru-RU')} токенов на запрос`;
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
      setNote('Сохранено · с запуска следующей задачи');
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
      <div className="card-title">MCP задачам</div>
      <p className="muted small">
        Каждый MCP-сервер кладёт описания своих инструментов в каждый запрос агента. «Авто» подключает задаче только нужные: по заголовку, описанию и задаче Redmine (БД и SQL — базы, Grafana и метрики —
        Grafana, интернет и документация — web), плюс что попросил куратор. Агент может попросить сервер по ходу работы — куратор решает, сессия перезапускается с тем же разговором.
      </p>
      <label className="field">
        <span>Серверы агентам задач</span>
        <select
          value={v?.mode ?? 'all'}
          disabled={busy || !v}
          onChange={(e) => void save({ mcpPerTask: e.target.value })}
        >
          <option value="auto">авто — только нужные задаче</option>
          <option value="all">все — как раньше</option>
        </select>
      </label>
      {view.error && !v && <p className="muted small">не подключено</p>}
      {v && (
        <ul className="mcp-cost-list">
          <li>
            <span className="mcp-cost-name">
              {v.board.name} <small className="muted">доска · всегда</small>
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
                всегда
              </label>
            </li>
          ))}
          {v.servers.length === 0 && <li className="muted small">Своих серверов, MCP прода и поиска в интернете у проекта нет — только доска.</li>}
        </ul>
      )}
      {v && (
        <div className="settings-inline">
          <span className="small">
            Все вместе: ~{(v.total + v.board.tokens).toLocaleString('ru-RU')} токенов на запрос · минимум (только доска): ~{v.board.tokens.toLocaleString('ru-RU')}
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
          {busy ? 'Измеряю…' : 'Измерить'}
        </button>
        <span className="small muted">{note ?? '≈ — оценка по числу инструментов, ~ — по их описаниям (tools/list)'}</span>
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
  const reflink = s.reflink == null ? 'не проверено' : s.reflink ? 'reflink есть — копирование почти мгновенное' : 'reflink нет — обычное копирование';
  return (
    <div className="warm-status small">
      <div>
        <span className={s.reflink ? 'warm-ok' : 'muted'}>{reflink}</span> <small className="muted">({s.cacheDir})</small>
      </div>
      {s.packageCaches.length > 0 && (
        <div className="muted">
          Общие кэши пакетов:{' '}
          {s.packageCaches.map((c) => `${c.var}${c.owner ? ' (задан владельцем)' : ''} → ${c.path ?? 'менеджер не найден'}`).join(' · ')}
        </div>
      )}
    </div>
  );
}
