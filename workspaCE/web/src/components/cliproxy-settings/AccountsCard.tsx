import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../../api.ts';
import { t, tMap } from '../../i18n/index.ts';
import { type ProxyTest, proxyChip, proxyFormatError, proxyTestText } from '../../cliproxyProxy.ts';
import type { Status, Account, Quiet, LoginView } from './types.ts';
import { Chip, useAction, Msg } from './ui.tsx';

// ---------- учётки и вход ----------

const LOGIN_NAMES = tMap({
  'claude-login': 'integrations.accounts.login.claude',
  'codex-login': 'integrations.accounts.login.codex',
  'codex-device-login': 'integrations.accounts.login.codexDevice',
  'antigravity-login': 'integrations.accounts.login.antigravity',
  'kimi-login': 'integrations.accounts.login.kimi',
  'kimi-ai-login': 'integrations.accounts.login.kimiAi',
  'xai-login': 'integrations.accounts.login.xai',
  'devin-login': 'integrations.accounts.login.devin',
  'meta-login': 'integrations.accounts.login.meta',
  login: 'integrations.accounts.login.gemini',
  'qwen-login': 'integrations.accounts.login.qwen',
  'iflow-login': 'integrations.accounts.login.iflow',
}) as Record<string, string>;

/** Свой прокси учётки: задать, очистить (общий), direct, проверить. */
function AccountProxyEdit({ a, onSaved }: { a: Account; onSaved: () => void }) {
  const [value, setValue] = useState(a.proxyUrl ?? '');
  const [busy, setBusy] = useState<string | null>(null);
  const [msg, setMsg] = useState<{ text: string; error: boolean } | null>(null);
  useEffect(() => setValue(a.proxyUrl ?? ''), [a.proxyUrl]);
  const url = `/api/cliproxy/admin/accounts/${encodeURIComponent(a.name)}`;
  const formatError = proxyFormatError(value);
  const save = async (v: string) => {
    const err = proxyFormatError(v);
    if (err) return setMsg({ text: err, error: true });
    setBusy('save');
    setMsg(null);
    try {
      const r = await api<{ proxyUrl: string | null }>(url, { json: { proxyUrl: v } });
      setValue(r.proxyUrl ?? '');
      setMsg({ text: r.proxyUrl ? t('integrations.accounts.proxySaved', { proxy: r.proxyUrl === 'direct' ? t('integrations.proxy.chipDirect') : r.proxyUrl }) : t('integrations.accounts.proxySavedShared'), error: false });
      onSaved();
    } catch (e) {
      setMsg({ text: errorText(e), error: true });
    } finally {
      setBusy(null);
    }
  };
  const test = async () => {
    setBusy('test');
    setMsg(null);
    try {
      const r = await api<ProxyTest>(`${url}/proxy-test`, { json: { proxyUrl: value } });
      setMsg({ text: proxyTestText(r), error: !r.ok });
    } catch (e) {
      setMsg({ text: errorText(e), error: true });
    } finally {
      setBusy(null);
    }
  };
  return (
    <div className="cpx-proxy">
      <div className="cpx-actions">
        <input
          value={value}
          placeholder={t('integrations.accounts.proxyPlaceholder')}
          aria-label={t('integrations.accounts.proxyAria', { label: a.label })}
          onChange={(e) => setValue(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') void save(value);
          }}
        />
        <button
          type="button"
          className="btn small primary"
          disabled={busy !== null || formatError !== null}
          onClick={() => void save(value)}
        >
          {t('common.save')}
        </button>
        <button
          type="button"
          className="btn small"
          disabled={busy !== null}
          title={t('integrations.accounts.directTitle')}
          onClick={() => void save('direct')}
        >
          direct
        </button>
        <button
          type="button"
          className="btn small"
          disabled={busy !== null || !a.proxyUrl}
          title={t('integrations.accounts.clearTitle')}
          onClick={() => void save('')}
        >
          {t('integrations.accounts.clear')}
        </button>
        <button
          type="button"
          className="btn small"
          disabled={busy !== null || formatError !== null}
          title={t('integrations.accounts.testTitle')}
          onClick={() => void test()}
        >
          {busy === 'test' ? t('integrations.accounts.testing') : t('integrations.accounts.test')}
        </button>
      </div>
      <Msg msg={formatError ? { text: formatError, error: true } : msg} />
    </div>
  );
}

export function AccountsCard({ s, tick }: { s: Status; tick: number }) {
  const [ver, setT] = useState(0);
  const data = useApi<Quiet & { accounts?: Account[] }>('/api/cliproxy/accounts', tick + ver);
  const { busy, msg, run } = useAction(() => setT((x) => x + 1));
  const [flag, setFlag] = useState('');
  const [login, setLogin] = useState<LoginView | null>(null);
  const [paste, setPaste] = useState('');
  const [proxyOpen, setProxyOpen] = useState<string | null>(null);
  useEffect(() => {
    if (!login || login.done) return;
    const id = setInterval(() => {
      api<LoginView>(`/api/cliproxy/admin/login/${login.id}`)
        .then((v) => {
          setLogin(v);
          if (v.done) setT((x) => x + 1);
        })
        .catch(() => {});
    }, 1500);
    return () => clearInterval(id);
  }, [login]);
  const d = data.data;
  const flags = s.loginFlags;
  return (
    <section className="card">
      <div className="card-title cpx-title">
        <span>{t('integrations.accounts.title')}</span>
        <a
          className="small"
          href="#/limits"
        >
          {t('integrations.accounts.limits')}
        </a>
      </div>
      {!d ? null : !d.connected ? (
        <p className="muted small">{d.reason ?? t('integrations.accounts.notConnected')}</p>
      ) : d.error ? (
        <div className="cpx-err">{d.error}</div>
      ) : (d.accounts ?? []).length === 0 ? (
        <p className="muted small">{t('integrations.accounts.none')}</p>
      ) : (
        <div className="cpx-list">
          {(d.accounts ?? []).map((a) => (
            <div
              key={a.name}
              className="cpx-item"
            >
              <div className="cpx-item-main">
                <b>{a.label}</b> <span className="muted small">{a.provider}</span>{' '}
                {a.disabled ? <Chip tone="off">{t('integrations.accounts.disabled')}</Chip> : a.unavailable ? <Chip tone="warn">{t('integrations.accounts.unavailable')}</Chip> : <Chip tone="ok">{a.status}</Chip>}
                {proxyChip(a) && (
                  <span title={a.proxyUrl ?? ''}>
                    <Chip tone={a.proxyUrl === 'direct' ? 'off' : 'warn'}>{proxyChip(a)}</Chip>
                  </span>
                )}
                {a.message && <div className="muted small">{a.message}</div>}
                <div className="muted small cpx-mono">{a.name}</div>
              </div>
              <div className="cpx-item-actions">
                <button
                  type="button"
                  className={`btn small${proxyOpen === a.name ? ' primary' : ''}`}
                  title={t('integrations.accounts.proxyOwn')}
                  onClick={() => setProxyOpen(proxyOpen === a.name ? null : a.name)}
                >
                  {t('integrations.accounts.proxy')}
                </button>
                {a.kind !== 'key' && (
                  <button
                    type="button"
                    className="btn small"
                    disabled={busy !== null}
                    onClick={() => void run(a.name, async () => void (await api(`/api/cliproxy/admin/accounts/${encodeURIComponent(a.name)}`, { json: { disabled: !a.disabled } })))}
                  >
                    {a.disabled ? t('integrations.accounts.enable') : t('integrations.accounts.disable')}
                  </button>
                )}
                {a.kind !== 'key' && (
                  <button
                    type="button"
                    className="btn small danger"
                    disabled={busy !== null}
                    onClick={() => {
                      if (confirm(t('integrations.accounts.confirmDelete', { label: a.label, name: a.name })))
                        void run(a.name, async () => void (await api(`/api/cliproxy/admin/accounts/${encodeURIComponent(a.name)}`, { method: 'DELETE' })));
                    }}
                  >
                    {t('common.delete')}
                  </button>
                )}
              </div>
              {proxyOpen === a.name && (
                <AccountProxyEdit
                  a={a}
                  onSaved={() => setT((x) => x + 1)}
                />
              )}
            </div>
          ))}
        </div>
      )}
      {flags.length > 0 && (
        <div className="cpx-login">
          <div className="sub-title">{t('integrations.accounts.addLogin')}</div>
          <div className="cpx-actions">
            <select
              value={flag}
              onChange={(e) => setFlag(e.target.value)}
            >
              <option value="">{t('integrations.accounts.provider')}</option>
              {flags.map((f) => (
                <option
                  key={f}
                  value={f}
                >
                  {LOGIN_NAMES[f] ?? f}
                </option>
              ))}
            </select>
            <button
              type="button"
              className="btn primary"
              disabled={!flag || busy !== null || (login !== null && !login.done)}
              onClick={() =>
                void run('login', async () => {
                  setLogin(await api<LoginView>('/api/cliproxy/admin/login', { json: { flag } }));
                })
              }
            >
              {t('integrations.accounts.login')}
            </button>
          </div>
          {login && (
            <div className="cpx-login-box">
              <div>
                <b>{LOGIN_NAMES[login.flag] ?? login.flag}</b>{' '}
                {login.done ? login.ok ? <Chip tone="ok">{t('common.done').toLowerCase()}</Chip> : <Chip tone="fail">{t('integrations.accounts.loginFailed')}</Chip> : <Chip tone="warn">{t('integrations.accounts.loginWaiting')}</Chip>}
              </div>
              {login.url && (
                <div>
                  {t('integrations.accounts.open')}{' '}
                  <a
                    href={login.url}
                    target="_blank"
                    rel="noreferrer"
                    className="cpx-url"
                  >
                    {login.url}
                  </a>
                </div>
              )}
              {login.code && (
                <div>
                  {t('integrations.accounts.code')} <span className="cpx-code">{login.code}</span>
                </div>
              )}
              {login.error && <div className="cpx-err">{login.error}</div>}
              {!login.done && (
                <div className="cpx-actions">
                  <input
                    placeholder={t('integrations.accounts.pastePlaceholder')}
                    value={paste}
                    onChange={(e) => setPaste(e.target.value)}
                  />
                  <button
                    type="button"
                    className="btn"
                    disabled={!paste.trim()}
                    onClick={() =>
                      void run('paste', async () => {
                        await api(`/api/cliproxy/admin/login/${login.id}/input`, { json: { text: paste } });
                        setPaste('');
                      })
                    }
                  >
                    {t('integrations.accounts.send')}
                  </button>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => void run('cancel', async () => void (await api(`/api/cliproxy/admin/login/${login.id}/cancel`, { method: 'POST' })))}
                  >
                    {t('common.cancel')}
                  </button>
                </div>
              )}
              <details>
                <summary className="muted small">{t('integrations.accounts.output')}</summary>
                <pre className="cpx-log">{login.lines.join('\n')}</pre>
              </details>
            </div>
          )}
        </div>
      )}
      <Msg msg={msg} />
    </section>
  );
}
