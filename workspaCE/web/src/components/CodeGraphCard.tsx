import { useEffect, useState } from 'react';
import type { CodeGraphInfo, ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useBothub } from '../desk.ts';
import { relativeTime } from '../format.ts';
import { Toggle } from './SettingsView.tsx';

/**
 * «Граф кода» в настройках проекта (`codeGraph` в записи проекта, `board/code_graph_desk.rs`):
 * индекс символов репозиториев и инструменты find_symbol / symbol_context / file_outline в MCP доски.
 * Действует сразу; новая сессия агента получает инструменты при запуске.
 */

const obj = (v: unknown): Record<string, unknown> => (typeof v === 'object' && v !== null ? (v as Record<string, unknown>) : {});
const kb = (n: number) => (n >= 1024 * 1024 ? `${(n / 1024 / 1024).toFixed(1)} МБ` : `${Math.max(1, Math.round(n / 1024))} КБ`);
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
      setTick((t) => t + 1);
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
        Граф кода <span className={`chip tiny${on ? ' ok' : ''}`}>{on ? (info?.models === 'nonClaude' ? 'подключено · не Claude' : 'подключено') : 'не подключено'}</span>
      </div>
      <p className="muted small">
        Агенты ищут код по имени символа, а не grep и чтением файлов целиком: <code>find_symbol</code> — где определено, <code>symbol_context</code> — тело,
        кто вызывает и что использует (в пределах бюджета токенов), <code>file_outline</code> — оглавление файла. Индекс строится локально, без LLM, код
        никуда не уходит.
      </p>
      <Toggle
        checked={d.enabled}
        onChange={(v) => set('enabled', v)}
        label="Граф кода агентам задач и куратору"
        hint="инструменты в MCP доски slvs и строка-подсказка в промпте задачи"
      />
      <Toggle
        checked={d.nonClaude}
        onChange={(v) => set('nonClaude', v)}
        label="Только моделям не Claude"
        hint={`GPT, Gemini, Grok через CLIProxy, ${bothub ? 'BotHub, ' : ''}Cursor: они чаще ищут grep’ом, а описания инструментов без кэша дороже`}
      />
      <div className="settings-inline">
        <button
          type="button"
          className="btn small"
          disabled={!!state.busy || !dirty}
          onClick={() => void save()}
        >
          {state.busy === 'save' ? 'Сохраняю…' : 'Сохранить'}
        </button>
        <button
          type="button"
          className="btn small"
          disabled={!!state.busy || !on}
          onClick={() => void rebuild()}
        >
          {state.busy === 'rebuild' ? 'Собираю…' : 'Пересобрать'}
        </button>
        {state.saved && !dirty && <span className="small muted">Сохранено · действует с новой сессии агента</span>}
        {state.error && <span className="small error-text">{state.error}</span>}
      </div>
      {info && (
        <>
          <p className="small muted">
            {info.engine}. Языки: {info.languages.join(', ')}. Описания инструментов — ≈{info.toolTokens} токенов в каждом запросе сессии.
          </p>
          {info.repos.map((r) => (
            <div
              className="small"
              key={r.name}
            >
              <b>{r.name}</b>{' '}
              {r.stats?.error ? (
                <span className="muted">— не индексируется: {r.stats.error}</span>
              ) : r.stats?.builtAt ? (
                <span className="muted">
                  — собран {relativeTime(r.stats.builtAt)}: {r.stats.files} файлов, {r.stats.symbols} символов, индекс ≈{kb(r.stats.indexBytes)}, {r.stats.ms} мс
                </span>
              ) : (
                <span className="muted">— ещё не собран{on ? ' (соберётся при первом запросе)' : ''}</span>
              )}
            </div>
          ))}
          {info.overhead.length > 0 && (
            <details className="small">
              <summary>Цена описаний инструментов за запрос (по таблице цен)</summary>
              <dl className="kv small">
                {info.overhead.map((o) => (
                  <div
                    key={o.model}
                    style={{ display: 'contents' }}
                  >
                    <dt>{o.model}</dt>
                    <dd>
                      {usd(o.uncached)} без кэша · {usd(o.cached)} из кэша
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
