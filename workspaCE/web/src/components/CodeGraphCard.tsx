import { useEffect, useState } from 'react';
import type { CodeGraphInfo, ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useBothub } from '../desk.ts';
import { relativeTime } from '../format.ts';
import { t } from '../i18n/index.ts';
import { Toggle } from './SettingsView.tsx';

/**
 * «Граф кода» в настройках проекта (`codeGraph` в записи проекта, `board/code_graph_desk.rs`):
 * индекс символов репозиториев и инструменты find_symbol / symbol_context / file_outline в MCP доски.
 * Действует сразу; новая сессия агента получает инструменты при запуске.
 */

const obj = (v: unknown): Record<string, unknown> => (typeof v === 'object' && v !== null ? (v as Record<string, unknown>) : {});
const kb = (n: number) => (n >= 1024 * 1024 ? t('common.size.mb', { n: (n / 1024 / 1024).toFixed(1) }) : t('common.size.kb', { n: Math.max(1, Math.round(n / 1024)) }));
const usd = (x: number) => `$${x < 0.0001 ? x.toFixed(6) : x.toFixed(4)}`;

export function CodeGraphCard({ project, onSaved }: { project: ProjectSettings; onSaved: (i: SettingsInfo) => void }) {
  const [tick, setTick] = useState(0);
  const bothub = useBothub();
  const res = useApi<CodeGraphInfo>(`/api/p/${encodeURIComponent(project.id)}/code-graph`, tick);
  const [rebuilt, setRebuilt] = useState<CodeGraphInfo | null>(null);
  const g = obj(project.codeGraph);
  const init = () => ({ enabled: g.enabled === true, nonClaude: g.models === 'nonClaude' });
  const [d, setD] = useState(init);
  const [state, setState] = useState<{ busy?: 'save' | 'rebuild'; error?: string; saved?: boolean }>({});
  useEffect(() => setD(init()), [project.id, JSON.stringify(project.codeGraph)]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => setRebuilt(null), [res.data]);
  const info = rebuilt ?? res.data;
  // Маршрута нет (старый сервер) — карточку не показываем.
  if (res.error && !info) return null;
  const dirty = JSON.stringify(d) !== JSON.stringify(init());
  const set = (k: 'enabled' | 'nonClaude', v: boolean) => {
    setState({});
    setD((x) => ({ ...x, [k]: v }));
  };
  const save = async () => {
    setState({ busy: 'save' });
    try {
      const codeGraph = { enabled: d.enabled, models: d.nonClaude ? 'nonClaude' : 'all' };
      onSaved(await api<SettingsInfo>(`/api/settings/projects/${project.id}`, { method: 'PUT', json: { codeGraph } }));
      setState({ saved: true });
      setTick((n) => n + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const rebuild = async () => {
    setState({ busy: 'rebuild' });
    try {
      setRebuilt(await api<CodeGraphInfo>(`/api/p/${encodeURIComponent(project.id)}/code-graph/rebuild`, { method: 'POST' }));
      setState({});
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const on = info?.enabled ?? false;
  return (
    <section className="card">
      <div className="card-title">
        {t('integrations.codeGraph.title')} <span className={`chip tiny${on ? ' ok' : ''}`}>{on ? (info?.models === 'nonClaude' ? t('integrations.codeGraph.connectedNonClaude') : t('integrations.codeGraph.connected')) : t('integrations.accounts.notConnected')}</span>
      </div>
      <p className="muted small">
        {t('integrations.codeGraph.intro1')} <code>find_symbol</code> {t('integrations.codeGraph.intro2')} <code>symbol_context</code> {t('integrations.codeGraph.intro3')}{' '}
        <code>file_outline</code> {t('integrations.codeGraph.intro4')}
      </p>
      <Toggle
        checked={d.enabled}
        onChange={(v) => set('enabled', v)}
        label={t('integrations.codeGraph.enableLabel')}
        hint={t('integrations.codeGraph.enableHint')}
      />
      <Toggle
        checked={d.nonClaude}
        onChange={(v) => set('nonClaude', v)}
        label={t('integrations.codeGraph.nonClaudeLabel')}
        hint={t('integrations.codeGraph.nonClaudeHint', { bothub: bothub ? 'BotHub, ' : '' })}
      />
      <div className="settings-inline">
        <button
          type="button"
          className="btn small"
          disabled={!!state.busy || !dirty}
          onClick={() => void save()}
        >
          {state.busy === 'save' ? t('common.saving') : t('common.save')}
        </button>
        <button
          type="button"
          className="btn small"
          disabled={!!state.busy || !on}
          onClick={() => void rebuild()}
        >
          {state.busy === 'rebuild' ? t('integrations.codeGraph.rebuilding') : t('integrations.codeGraph.rebuild')}
        </button>
        {state.saved && !dirty && <span className="small muted">{t('integrations.codeGraph.saved')}</span>}
        {state.error && <span className="small error-text">{state.error}</span>}
      </div>
      {info && (
        <>
          <p className="small muted">
            {t('integrations.codeGraph.info', { engine: info.engine, languages: info.languages.join(', '), tokens: info.toolTokens })}
          </p>
          {info.repos.map((r) => (
            <div
              className="small"
              key={r.name}
            >
              <b>{r.name}</b>{' '}
              {r.stats?.error ? (
                <span className="muted">{t('integrations.codeGraph.notIndexed', { error: r.stats.error })}</span>
              ) : r.stats?.builtAt ? (
                <span className="muted">
                  {t('integrations.codeGraph.built', { when: relativeTime(r.stats.builtAt), files: r.stats.files, symbols: r.stats.symbols, size: kb(r.stats.indexBytes), ms: r.stats.ms })}
                </span>
              ) : (
                <span className="muted">{t('integrations.codeGraph.notBuilt')}{on ? t('integrations.codeGraph.builtOnDemand') : ''}</span>
              )}
            </div>
          ))}
          {info.overhead.length > 0 && (
            <details className="small">
              <summary>{t('integrations.codeGraph.overhead')}</summary>
              <dl className="kv small">
                {info.overhead.map((o) => (
                  <div
                    key={o.model}
                    style={{ display: 'contents' }}
                  >
                    <dt>{o.model}</dt>
                    <dd>
                      {t('integrations.codeGraph.price', { uncached: usd(o.uncached), cached: usd(o.cached) })}
                    </dd>
                  </div>
                ))}
              </dl>
            </details>
          )}
        </>
      )}
    </section>
  );
}
