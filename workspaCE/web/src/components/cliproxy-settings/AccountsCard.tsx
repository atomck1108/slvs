import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../../api.ts';
import { type ProxyTest, proxyChip, proxyFormatError, proxyTestText } from '../../cliproxyProxy.ts';
import type { Status, Account, Quiet, LoginView } from './types.ts';
import { Chip, useAction, Msg } from './ui.tsx';

// ---------- учётки и вход ----------

const LOGIN_NAMES: Record<string, string> = {
  'claude-login': 'Claude (подписка)',
  'codex-login': 'ChatGPT / Codex',
  'codex-device-login': 'ChatGPT / Codex по коду',
  'antigravity-login': 'Antigravity (Gemini, Claude)',
  'kimi-login': 'Kimi',
  'kimi-ai-login': 'Kimi.ai',
  'xai-login': 'xAI (Grok)',
  'devin-login': 'Devin',
  'meta-login': 'Meta',
  login: 'Gemini',
  'qwen-login': 'Qwen',
  'iflow-login': 'iFlow',
};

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
      setMsg({ text: r.proxyUrl ? `Сохранено: ${r.proxyUrl === 'direct' ? 'без прокси' : r.proxyUrl}` : 'Сохранено: общий прокси из конфигурации', error: false });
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
          placeholder="пусто — общий прокси; direct — без прокси; socks5://user:pass@host:1080"
          aria-label={`Прокси учётки ${a.label}`}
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
          Сохранить
        </button>
        <button
          type="button"
          className="btn small"
          disabled={busy !== null}
          title="Без прокси, даже если в конфигурации задан общий"
          onClick={() => void save('direct')}
        >
          direct
        </button>
        <button
          type="button"
          className="btn small"
          disabled={busy !== null || !a.proxyUrl}
          title="Вернуть общий прокси из конфигурации"
          onClick={() => void save('')}
        >
          Очистить
        </button>
        <button
          type="button"
          className="btn small"
          disabled={busy !== null || formatError !== null}
          title="Запрос через этот прокси к адресу провайдера"
          onClick={() => void test()}
        >
          {busy === 'test' ? 'Проверяю…' : 'Проверить'}
        </button>
      </div>
      <Msg msg={formatError ? { text: formatError, error: true } : msg} />
    </div>
  );
}

export function AccountsCard({ s, tick }: { s: Status; tick: number }) {
  const [t, setT] = useState(0);
  const data = useApi<Quiet & { accounts?: Account[] }>('/api/cliproxy/accounts', tick + t);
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
        <span>Учётки</span>
        <a
          className="small"
          href="#/limits"
        >
          Лимиты →
        </a>
      </div>
      {!d ? null : !d.connected ? (
        <p className="muted small">{d.reason ?? 'не подключено'}</p>
      ) : d.error ? (
        <div className="cpx-err">{d.error}</div>
      ) : (d.accounts ?? []).length === 0 ? (
        <p className="muted small">Учёток нет.</p>
      ) : (
        <div className="cpx-list">
          {(d.accounts ?? []).map((a) => (
            <div
              key={a.name}
              className="cpx-item"
            >
              <div className="cpx-item-main">
                <b>{a.label}</b> <span className="muted small">{a.provider}</span>{' '}
                {a.disabled ? <Chip tone="off">выключена</Chip> : a.unavailable ? <Chip tone="warn">недоступна</Chip> : <Chip tone="ok">{a.status}</Chip>}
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
                  title="Свой прокси учётки"
                  onClick={() => setProxyOpen(proxyOpen === a.name ? null : a.name)}
                >
                  Прокси
                </button>
                {a.kind !== 'key' && (
                  <button
                    type="button"
                    className="btn small"
                    disabled={busy !== null}
                    onClick={() => void run(a.name, async () => void (await api(`/api/cliproxy/admin/accounts/${encodeURIComponent(a.name)}`, { json: { disabled: !a.disabled } })))}
                  >
                    {a.disabled ? 'Включить' : 'Выключить'}
                  </button>
                )}
                {a.kind !== 'key' && (
                  <button
                    type="button"
                    className="btn small danger"
                    disabled={busy !== null}
                    onClick={() => {
                      if (confirm(`Удалить учётку ${a.label}? Файл ${a.name} будет удалён из папки учёток.`))
                        void run(a.name, async () => void (await api(`/api/cliproxy/admin/accounts/${encodeURIComponent(a.name)}`, { method: 'DELETE' })));
                    }}
                  >
                    Удалить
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
          <div className="sub-title">Добавить вход</div>
          <div className="cpx-actions">
            <select
              value={flag}
              onChange={(e) => setFlag(e.target.value)}
            >
              <option value="">Провайдер…</option>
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
              Войти
            </button>
          </div>
          {login && (
            <div className="cpx-login-box">
              <div>
                <b>{LOGIN_NAMES[login.flag] ?? login.flag}</b>{' '}
                {login.done ? login.ok ? <Chip tone="ok">готово</Chip> : <Chip tone="fail">не удалось</Chip> : <Chip tone="warn">ждёт входа</Chip>}
              </div>
              {login.url && (
                <div>
                  Откройте:{' '}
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
                  Код: <span className="cpx-code">{login.code}</span>
                </div>
              )}
              {login.error && <div className="cpx-err">{login.error}</div>}
              {!login.done && (
                <div className="cpx-actions">
                  <input
                    placeholder="адрес из браузера, если возврат не сработал"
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
                    Отправить
                  </button>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => void run('cancel', async () => void (await api(`/api/cliproxy/admin/login/${login.id}/cancel`, { method: 'POST' })))}
                  >
                    Отменить
                  </button>
                </div>
              )}
              <details>
                <summary className="muted small">Вывод</summary>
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
