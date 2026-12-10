import { useState } from 'react';
import { api, errorText, useApi } from '../../api.ts';
import { t } from '../../i18n/index.ts';
import type { Quiet, Check, ModelTest } from './types.ts';
import { Chip, Row } from './ui.tsx';

// ---------- модели ----------

export function ModelsCard({ tick }: { tick: number }) {
  const data = useApi<Quiet & { models?: { groups: Record<string, string[]>; total: number }; image?: string[] }>('/api/cliproxy/models', tick);
  const [tests, setTests] = useState<Record<string, ModelTest | 'busy'>>({});
  const test = async (model: string) => {
    setTests((p) => ({ ...p, [model]: 'busy' }));
    try {
      const r = await api<ModelTest>('/api/cliproxy/admin/models/test', { json: { model } });
      setTests((p) => ({ ...p, [model]: r }));
    } catch (e) {
      setTests((p) => ({ ...p, [model]: { model, ok: false, ms: 0, status: null, reply: null, error: errorText(e) } }));
    }
  };
  const d = data.data;
  return (
    <section className="card">
      <div className="card-title">{t('integrations.models.title')}</div>
      {!d ? null : !d.connected ? (
        <p className="muted small">{d.reason ?? t('integrations.accounts.notConnected')}</p>
      ) : d.error ? (
        <div className="cpx-err">{d.error}</div>
      ) : (
        <>
          <p className="muted small">
            {t('integrations.models.intro', { n: d.models?.total ?? 0 })}
          </p>
          {(d.image?.length ?? 0) > 0 && (
            <details className="cpx-group">
              <summary>
                {t('integrations.models.images')} <span className="muted small">{t('integrations.models.imagesInfo', { n: d.image!.length })}</span>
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
                      <span className="muted small">{t('integrations.accounts.testing').toLowerCase()}</span>
                    ) : r ? (
                      <span className={`small ${r.ok ? 'cpx-ok-text' : 'cpx-err-text'}`}>
                        {r.ok ? t('integrations.models.okMs', { ms: r.ms }) : t('integrations.models.failMs', { status: r.status ?? t('integrations.models.noReply'), ms: r.ms, error: r.error ?? '' })}
                      </span>
                    ) : null}
                    <button
                      type="button"
                      className="btn small"
                      disabled={r === 'busy'}
                      onClick={() => void test(m)}
                    >
                      {t('integrations.accounts.test')}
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
  const [ver, setT] = useState(0);
  const [q, setQ] = useState('');
  const [applied, setApplied] = useState('');
  const data = useApi<{ source: string; lines: string[] }>(`/api/cliproxy/logs?lines=300&q=${encodeURIComponent(applied)}`, tick + ver);
  return (
    <section className="card">
      <div className="card-title">{t('integrations.logs.title')}</div>
      <div className="cpx-actions">
        <input
          placeholder={t('integrations.logs.filter')}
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
          {t('common.refresh')}
        </button>
      </div>
      {data.data && (
        <>
          <div className="muted small">{t('integrations.logs.source', { source: data.data.source })}</div>
          {data.data.lines.length ? <pre className="cpx-log">{data.data.lines.join('\n')}</pre> : <p className="muted small">{t('integrations.logs.empty')}</p>}
        </>
      )}
    </section>
  );
}

export function DiagCard({ tick }: { tick: number }) {
  const [ver, setT] = useState(-1);
  const data = useApi<{ checks: Check[] }>(ver >= 0 ? `/api/cliproxy/diagnostics?t=${tick + ver}` : null);
  return (
    <section className="card">
      <div className="card-title cpx-title">
        <span>{t('integrations.diag.title')}</span>
        <button
          type="button"
          className="btn small"
          disabled={data.loading}
          onClick={() => setT((x) => x + 1)}
        >
          {data.loading ? t('integrations.accounts.testing') : t('integrations.diag.checkAll')}
        </button>
      </div>
      {ver < 0 && <p className="muted small">{t('integrations.diag.intro')}</p>}
      {data.data && (
        <div className="cpx-rows">
          {data.data.checks.map((c, i) => (
            <Row
              key={`${c.id}-${i}`}
              label={c.label}
            >
              <Chip tone={c.state}>{c.state === 'ok' ? t('integrations.bothubSync.ok') : c.state === 'warn' ? t('integrations.diag.warn') : c.state === 'fail' ? t('common.error').toLowerCase() : t('integrations.accounts.notConnected')}</Chip> {c.detail}
            </Row>
          ))}
        </div>
      )}
    </section>
  );
}
