import { useState } from 'react';
import type { ProdMcpStatus, ProjectSettings, SettingsInfo } from '../../../../shared/types.ts';
import { api, errorText, useApi } from '../../api.ts';
import { ProdMcpDialog } from '../ProdMcp.tsx';
import type { Draft } from './draft.ts';
import { Field, Toggle } from './fields.tsx';

export function RedmineCard({
  project,
  d,
  set,
  info,
  onSecrets,
}: {
  project: ProjectSettings;
  d: Draft;
  set: <K extends keyof Draft>(k: K, v: Draft[K]) => void;
  info: SettingsInfo;
  onSecrets: () => void;
}) {
  const [key, setKey] = useState('');
  const [keySet, setKeySet] = useState(project.secrets.redmineApiKey);
  const [msg, setMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const saveKey = async (value: string | null) => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await api<{ secrets: { redmineApiKey: boolean } }>(`/api/settings/projects/${project.id}/secrets`, { json: { redmineApiKey: value } });
      setKeySet(r.secrets.redmineApiKey);
      setKey('');
      setMsg(value ? 'Ключ сохранён' : 'Ключ убран');
      onSecrets();
    } catch (e) {
      setMsg(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const check = async () => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await api<{ ok: boolean; message: string }>(`/api/p/${project.id}/redmine/check`, { method: 'POST' });
      setMsg(r.message);
    } catch (e) {
      setMsg(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const legacy = typeof project.redmine === 'object' && project.redmine?.envFallback;
  const first = info.redmineProject === project.id;
  return (
    <section className="card">
      <div className="card-title">Redmine</div>
      <Toggle
        checked={d.redmine}
        onChange={(v) => set('redmine', v)}
        label="Задачи из Redmine"
        hint="по желанию: без Redmine проект работает с GitHub, доской и заметками"
      />
      {d.redmine && (
        <>
          <div className="settings-grid">
            <Field label="Адрес Redmine">
              <input
                value={d.redmineUrl}
                placeholder="https://redmine.example.com"
                onChange={(e) => set('redmineUrl', e.target.value)}
              />
            </Field>
            <Field
              label="Ключ API"
              hint={keySet ? 'задан (не показывается)' : legacy ? 'не задан — «Проверить» поищет в старых местах (keys.env, MCP Redmine) и перенесёт сюда' : 'не задан'}
            >
              <div className="settings-inline">
                <input
                  type="password"
                  autoComplete="off"
                  value={key}
                  placeholder={keySet ? '••••••••' : 'вставьте ключ'}
                  onChange={(e) => setKey(e.target.value)}
                />
                <button
                  type="button"
                  className="btn small"
                  disabled={busy || !key.trim()}
                  onClick={() => void saveKey(key)}
                >
                  Задать
                </button>
                {keySet && (
                  <button
                    type="button"
                    className="btn ghost small"
                    disabled={busy}
                    onClick={() => void saveKey(null)}
                  >
                    Убрать
                  </button>
                )}
              </div>
            </Field>
          </div>
          <div className="settings-inline">
            <button
              type="button"
              className="btn ghost small"
              disabled={busy || !project.running}
              onClick={() => void check()}
              title={project.running ? 'Войти в Redmine этим ключом' : 'после перезапуска'}
            >
              Проверить
            </button>
            {msg && <span className="small">{msg}</span>}
          </div>
          {!first && info.redmineProject && (
            <p className="muted small">Страница задач Redmine панели — у первого проекта с Redmine; у этого проекта — свой адрес и ключ.</p>
          )}
          <details className="settings-more">
            <summary>Заметки задач и подсказки репозиториев</summary>
            <div className="settings-grid">
              <Field label="Папка заметок задач">
                <input
                  value={d.vaultTasks}
                  placeholder="Задачи"
                  onChange={(e) => set('vaultTasks', e.target.value)}
                />
              </Field>
              <Field label="Папка проектов">
                <input
                  value={d.vaultProjects}
                  placeholder="Проекты"
                  onChange={(e) => set('vaultProjects', e.target.value)}
                />
              </Field>
              <Field label="План работ">
                <input
                  value={d.vaultPlan}
                  placeholder="План работ.md"
                  onChange={(e) => set('vaultPlan', e.target.value)}
                />
              </Field>
              <Field
                label="Подсказки: вектор, проект Redmine, слово → репозитории (JSON)"
                wide
              >
                <textarea
                  rows={6}
                  className="mono"
                  value={d.hints}
                  onChange={(e) => set('hints', e.target.value)}
                />
              </Field>
            </div>
          </details>
        </>
      )}
    </section>
  );
}

export function ProdMcpCard({ project, d, set }: { project: ProjectSettings; d: Draft; set: <K extends keyof Draft>(k: K, v: Draft[K]) => void }) {
  const [open, setOpen] = useState(false);
  const base = `/api/p/${project.id}/prod-mcp`;
  const active = project.running && project.prodMcp === true;
  const status = useApi<ProdMcpStatus>(active ? base : null, open ? 1 : 0);
  return (
    <section className="card">
      <div className="card-title">MCP прода</div>
      <Toggle
        checked={d.prodMcp}
        onChange={(v) => set('prodMcp', v)}
        label="Базы и Grafana прода, только чтение"
        hint="ClickHouse, Postgres, Grafana из настроек Cursor и Claude — только сессиям этого проекта"
      />
      {active && status.data && (
        <div className="settings-inline">
          <span className="small muted">{status.data.kinds.map((k) => `${k.label}: ${k.servers.length ? 'есть' : 'не подключено'}`).join(' · ')}</span>
          <button
            type="button"
            className="btn ghost small"
            onClick={() => setOpen(true)}
          >
            Серверы…
          </button>
        </div>
      )}
      {d.prodMcp && !active && <p className="muted small">После перезапуска: импорт серверов из настроек Cursor и Claude по папкам проекта.</p>}
      {open && (
        <ProdMcpDialog
          base={base}
          status={status.data}
          onChanged={() => void status.reload()}
          onClose={() => setOpen(false)}
        />
      )}
    </section>
  );
}
