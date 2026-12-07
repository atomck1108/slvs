import { useState } from 'react';
import { api, errorText, useApi } from '../../api.ts';
import type { Quiet, Check, ModelTest } from './types.ts';
import { Chip, Row } from './ui.tsx';

// ---------- модели ----------

export function ModelsCard({ tick }: { tick: number }) {
  const data = useApi<Quiet & { models?: { groups: Record<string, string[]>; total: number }; image?: string[] }>('/api/cliproxy/models', tick);
  const [tests, setTests] = useState<Record<string, ModelTest | 'busy'>>({});
  const test = async (model: string) => {
    setTests((t) => ({ ...t, [model]: 'busy' }));
    try {
      const r = await api<ModelTest>('/api/cliproxy/admin/models/test', { json: { model } });
      setTests((t) => ({ ...t, [model]: r }));
    } catch (e) {
      setTests((t) => ({ ...t, [model]: { model, ok: false, ms: 0, status: null, reply: null, error: errorText(e) } }));
    }
  };
  const d = data.data;
  return (
    <section className="card">
      <div className="card-title">Модели</div>
      {!d ? null : !d.connected ? (
        <p className="muted small">{d.reason ?? 'не подключено'}</p>
      ) : d.error ? (
        <div className="cpx-err">{d.error}</div>
      ) : (
        <>
          <p className="muted small">
            {d.models?.total ?? 0} из /v1/models. «Проверить» — один короткий запрос: задержка и ошибка.
          </p>
          {(d.image?.length ?? 0) > 0 && (
            <details className="cpx-group">
              <summary>
                изображения <span className="muted small">· {d.image!.length} · /v1/images/generations и /v1/images/edits</span>
              </summary>
              <div className="cpx-mono small">{d.image!.join(', ')}</div>
            </details>
          )}
          {Object.entries(d.models?.groups ?? {}).map(([owner, list]) => (
            <details
              key={owner}
              className="cpx-group"
            >
              <summary>
                {owner} <span className="muted small">· {list.length}</span>
              </summary>
              {list.map((m) => {
                const r = tests[m];
                return (
                  <div
                    key={m}
                    className="cpx-model"
                  >
                    <span className="cpx-mono">{m}</span>
                    {r === 'busy' ? (
                      <span className="muted small">проверяю…</span>
                    ) : r ? (
                      <span className={`small ${r.ok ? 'cpx-ok-text' : 'cpx-err-text'}`}>
                        {r.ok ? `ok · ${r.ms} мс` : `${r.status ?? 'нет ответа'} · ${r.ms} мс · ${r.error ?? ''}`}
                      </span>
                    ) : null}
                    <button
                      type="button"
                      className="btn small"
                      disabled={r === 'busy'}
                      onClick={() => void test(m)}
                    >
                      Проверить
                    </button>
                  </div>
                );
              })}
            </details>
          ))}
        </>
      )}
    </section>
  );
}

// ---------- журнал и проверка ----------

export function LogsCard({ tick }: { tick: number }) {
  const [t, setT] = useState(0);
  const [q, setQ] = useState('');
  const [applied, setApplied] = useState('');
  const data = useApi<{ source: string; lines: string[] }>(`/api/cliproxy/logs?lines=300&q=${encodeURIComponent(applied)}`, tick + t);
  return (
    <section className="card">
      <div className="card-title">Журнал</div>
      <div className="cpx-actions">
        <input
          placeholder="фильтр"
          value={q}
          onChange={(e) => setQ(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') setApplied(q);
          }}
        />
        <button
          type="button"
          className="btn"
          onClick={() => {
            setApplied(q);
            setT((x) => x + 1);
          }}
        >
          Обновить
        </button>
      </div>
      {data.data && (
        <>
          <div className="muted small">Источник: {data.data.source}</div>
          {data.data.lines.length ? <pre className="cpx-log">{data.data.lines.join('\n')}</pre> : <p className="muted small">Пусто.</p>}
        </>
      )}
    </section>
  );
}

export function DiagCard({ tick }: { tick: number }) {
  const [t, setT] = useState(-1);
  const data = useApi<{ checks: Check[] }>(t >= 0 ? `/api/cliproxy/diagnostics?t=${tick + t}` : null);
  return (
    <section className="card">
      <div className="card-title cpx-title">
        <span>Проверка</span>
        <button
          type="button"
          className="btn small"
          disabled={data.loading}
          onClick={() => setT((x) => x + 1)}
        >
          {data.loading ? 'Проверяю…' : 'Проверить всё'}
        </button>
      </div>
      {t < 0 && <p className="muted small">Программа, служба, порт, ключи, /v1/models, управляющий API, провайдеры.</p>}
      {data.data && (
        <div className="cpx-rows">
          {data.data.checks.map((c, i) => (
            <Row
              key={`${c.id}-${i}`}
              label={c.label}
            >
              <Chip tone={c.state}>{c.state === 'ok' ? 'ок' : c.state === 'warn' ? 'внимание' : c.state === 'fail' ? 'ошибка' : 'не подключено'}</Chip> {c.detail}
            </Row>
          ))}
        </div>
      )}
    </section>
  );
}
