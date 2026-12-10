import { useEffect, useState } from 'react';
import type { ClientInfo, RemoteStatus } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { copyText, useDesk } from '../desk.ts';
import { dateTime, relativeTime } from '../format.ts';
import { t, tMap, type Key } from '../i18n/index.ts';
import { currentPushSubscription, deviceLabel, disablePush, enablePush, pushSupported } from '../remote.ts';
import { Icon } from './Icon.tsx';
import { CheckUpdatesButton, RollbackCard } from './UpdateBanner.tsx';

interface PairCode {
  code: string;
  expiresAt: string;
  links: { label: string; url: string; svg: string }[];
}

/** «Телефон»: уведомления, привязка, устройства, Tailscale и окно на ПК — одинаково на ПК и с привязанного телефона. */
export function RemoteView({ client }: { client: ClientInfo | null }) {
  return (
    <div className="page remote-page">
      <header className="page-head">
        <div>
          <h1>{client?.remote ? t('setup.remote.thisDevice') : t('setup.remote.phone')}</h1>
          <p className="muted">
            {client?.remote
              ? t('setup.remote.connectedAs', { label: client.device?.label ?? t('setup.remote.deviceFallback') })
              : t('setup.remote.samePanel')}
          </p>
        </div>
      </header>
      <PushCard client={client} />
      <RemoteAccess selfId={client?.remote ? (client.device?.id ?? null) : null} />
      <RenderModeCard remote={Boolean(client?.remote)} />
      <section className="card">
        <h2 className="card-title">{t('setup.remote.version')}</h2>
        <p className="muted">
          {t('setup.remote.versionText', { remote: client?.remote ? t('setup.remote.updateFromHere') : '' })}
        </p>
        <CheckUpdatesButton /> <RollbackCard />
      </section>
    </div>
  );
}

function PushCard({ client }: { client: ClientInfo | null }) {
  const { notify } = useDesk();
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    void currentPushSubscription().then((s) => setEnabled(Boolean(s)));
  }, []);

  const toggle = async () => {
    setBusy(true);
    try {
      if (enabled) {
        await disablePush();
        setEnabled(false);
      } else {
        await enablePush(client?.pushKey ?? '');
        setEnabled(true);
        notify(t('setup.remote.pushOn'), 'ok');
      }
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };

  const test = async () => {
    try {
      const r = await api<{ sent: number; failed: string[] }>('/api/push/test', { json: {} });
      notify(r.sent ? t('setup.remote.testSent') : r.failed.length ? t('setup.remote.testFailedWhy', { why: r.failed[0] }) : t('setup.remote.testFailed'), r.sent ? 'ok' : 'error');
    } catch (e) {
      notify(errorText(e), 'error');
    }
  };

  return (
    <section className="card">
      <h2 className="card-title">
        <Icon name="bell" /> {t('setup.remote.notifications')}
      </h2>
      <p className="muted small">{t('setup.remote.notificationsHint')}</p>
      {!pushSupported() ? (
        <p className="small">
          {t('setup.remote.noHttps')}
        </p>
      ) : (
        <div className="remote-actions">
          <button
            className={`btn ${enabled ? '' : 'primary'}`}
            disabled={busy || enabled === null}
            onClick={() => void toggle()}
          >
            {enabled ? t('setup.remote.disablePush') : t('setup.remote.enablePush')}
          </button>
          {enabled && (
            <button
              className="btn ghost"
              onClick={() => void test()}
            >
              {t('setup.remote.test')}
            </button>
          )}
        </div>
      )}
    </section>
  );
}

/** Привязка, Tailscale и устройства; `selfId` — устройство, с которого открыта панель (телефон). */
function RemoteAccess({ selfId }: { selfId: string | null }) {
  const { notify } = useDesk();
  const [tick, setTick] = useState(0);
  const status = useApi<RemoteStatus>('/api/remote/status', tick);
  const [pair, setPair] = useState<PairCode | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [now, setNow] = useState(Date.now());
  const s = status.data;

  useEffect(() => {
    if (!pair) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [pair]);
  const left = pair ? Math.max(0, Math.round((Date.parse(pair.expiresAt) - now) / 1000)) : 0;

  const run = async (key: string, fn: () => Promise<unknown>) => {
    setBusy(key);
    try {
      await fn();
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(null);
      setTick((t) => t + 1);
    }
  };

  return (
    <>
      <section className="card">
        <h2 className="card-title">
          <Icon name="phone" /> {t('setup.remote.pairTitle')}
        </h2>
        {s && !s.enabled && (
          <div className="banner warn">
            <Icon name="alert" />
            <span>{t('setup.remote.disabled', { port: s.port })}</span>
          </div>
        )}
        <p className="muted small">
          {t('setup.remote.pairHint')}
        </p>
        <div className="remote-actions">
          <button
            className="btn primary"
            disabled={busy !== null || !s?.enabled}
            onClick={() => void run('pair', async () => setPair(await api<PairCode>('/api/remote/pair-code', { json: {} })))}
          >
            {pair ? t('setup.remote.newCode') : t('setup.remote.showQr')}
          </button>
        </div>
        {pair && left > 0 && (
          <div className="pair-box">
            <div className="pair-code">
              {t('setup.remote.codeLine')}
              <code>{pair.code}</code>
              {t('setup.remote.codeLeft', { time: `${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')}` })}
            </div>
            <div className="pair-qrs">
              {pair.links.map((l) => (
                <figure
                  key={l.url}
                  className="pair-qr"
                >
                  {/* SVG сгенерирован на сервере пакетом qrcode из нашей же ссылки. */}
                  <div
                    className="qr"
                    dangerouslySetInnerHTML={{ __html: l.svg }}
                  />
                  <figcaption>
                    <strong>{l.label}</strong>
                    <button
                      className="link-small"
                      onClick={() => void copyText(l.url, notify)}
                    >
                      {l.url.split('#')[0]}
                    </button>
                  </figcaption>
                </figure>
              ))}
            </div>
            {!s?.tailscale.serveUrl && (
              <p className="muted small">{t('setup.remote.onlyHome')}</p>
            )}
          </div>
        )}
        {pair && left === 0 && <p className="muted small">{t('setup.remote.codeExpired')}</p>}
      </section>

      <section className="card">
        <h2 className="card-title">
          <Icon name="shield" /> {t('setup.remote.tailscale')}
        </h2>
        <p className="small">{s?.tailscale.message ?? t('setup.remote.checking')}</p>
        {s && !s.tailscale.installed && (
          <ol className="steps-list small">
            <li>
              {t('setup.remote.stepPc')}
              <code>sudo pacman -S tailscale</code>
              {t('setup.remote.stepThen')}
              <code>sudo systemctl enable --now tailscaled</code>
            </li>
            <li>
              <code>sudo tailscale up</code>
              {t('setup.remote.stepUp')}
            </li>
            <li>
              <code>sudo tailscale set --operator=$USER</code>
              {t('setup.remote.stepOperator')}
            </li>
            <li>{t('setup.remote.stepPhone')}</li>
          </ol>
        )}
        {s?.tailscale.running && (
          <div className="remote-actions">
            {s.tailscale.serveUrl ? (
              <>
                <button
                  className="btn"
                  onClick={() => void copyText(s.tailscale.serveUrl ?? '', notify)}
                >
                  <Icon name="copy" /> {s.tailscale.serveUrl}
                </button>
                <button
                  className="btn ghost"
                  disabled={busy !== null}
                  onClick={() => void run('ts-off', () => api('/api/remote/tailscale', { json: { enable: false } }))}
                >
                  {t('setup.remote.turnOff')}
                </button>
              </>
            ) : (
              <button
                className="btn primary"
                disabled={busy !== null}
                onClick={() => void run('ts-on', () => api('/api/remote/tailscale', { json: { enable: true } }))}
              >
                {busy === 'ts-on' && <span className="spinner small" />} {t('setup.remote.enableHttps')}
              </button>
            )}
          </div>
        )}
        <p className="muted small">
          {t('setup.remote.tsNote', { urls: s?.lanUrls.join(', ') || '—' })}
        </p>
      </section>

      <section className="card">
        <h2 className="card-title">{t('setup.remote.devices')}</h2>
        {s?.devices.length ? (
          <ul className="device-list">
            {s.devices.map((d) => (
              <li key={d.id}>
                <div>
                  <strong>{d.label}</strong>
                  {d.id === selfId && <span className="chip tiny accent">{t('setup.remote.thisChip')}</span>}
                  <div
                    className="muted small"
                    title={dateTime(d.lastSeen)}
                  >
                    {t('setup.remote.deviceSeen', { created: relativeTime(d.createdAt), seen: relativeTime(d.lastSeen) || t('setup.remote.never') })}
                    {d.lastIp ? ` · ${d.lastIp}` : ''}
                  </div>
                </div>
                <button
                  className="btn small danger"
                  disabled={busy !== null}
                  onClick={() => {
                    const self = d.id === selfId;
                    const ask = self
                      ? t('setup.remote.unpairConfirm', { label: d.label })
                      : t('setup.remote.revokeConfirm', { label: d.label });
                    if (!confirm(ask)) return;
                    if (self) {
                      void api(`/api/remote/devices/${d.id}`, { method: 'DELETE' })
                        .then(() => location.reload())
                        .catch((e: unknown) => notify(errorText(e), 'error'));
                    } else {
                      void run(`revoke:${d.id}`, () => api(`/api/remote/devices/${d.id}`, { method: 'DELETE' }));
                    }
                  }}
                >
                  {d.id === selfId ? t('setup.remote.unpair') : t('setup.remote.revoke')}
                </button>
              </li>
            ))}
          </ul>
        ) : (
          <p className="muted small">{t('setup.remote.noDevices')}</p>
        )}
        <p className="muted small">{t('setup.remote.subscriptions', { n: s?.push.subscriptions ?? 0 })}</p>
      </section>
    </>
  );
}

/** Экран телефона без привязки: вход по коду с ПК. */
export function PairScreen({ onPaired, error: initialError }: { onPaired: () => void; error: string | null }) {
  const [code, setCode] = useState('');
  const [error, setError] = useState<string | null>(initialError);
  const [busy, setBusy] = useState(false);

  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      await api('/api/pair', { json: { code: code.trim(), label: deviceLabel() } });
      onPaired();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="pair-screen">
      <div className="card pair-card">
        <img className="brand-mark big" src="/icon.svg" alt="" />
        <h1>S.L.V.S.</h1>
        <p className="muted">
          {t('setup.remote.notPaired')}
        </p>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          <input
            value={code}
            onChange={(e) => setCode(e.target.value.toUpperCase())}
            placeholder={t('setup.remote.codePlaceholder')}
            autoCapitalize="characters"
            autoComplete="one-time-code"
            aria-label={t('setup.remote.codeLabel')}
          />
          <button
            className="btn primary"
            disabled={busy || code.trim().length < 6}
          >
            {t('setup.remote.pair')}
          </button>
        </form>
        {error && <div className="banner error">{error}</div>}
      </div>
    </div>
  );
}

type RenderMode = 'auto' | 'dmabuf-off' | 'compositing-off' | 'system';

interface RenderModeView {
  setting: RenderMode;
  /** Решение при запуске окна; null — панель открыта не в окне S.L.V.S. (отдельный desk-server, браузер). */
  running: { setting: RenderMode; effective: 'dmabuf-off' | 'compositing-off' | 'system' | 'env'; reason: string; set: [string, string][]; smooth?: boolean } | null;
}

const RENDER_MODES: [RenderMode, Key][] = [
  ['auto', 'setup.remote.mode.auto'],
  ['dmabuf-off', 'setup.remote.mode.dmabufOff'],
  ['compositing-off', 'setup.remote.mode.compositingOff'],
  ['system', 'setup.remote.mode.system'],
];

const EFFECTIVE_TEXT = tMap({
  'dmabuf-off': 'setup.remote.eff.dmabufOff',
  'compositing-off': 'setup.remote.eff.compositingOff',
  system: 'setup.remote.eff.system',
  env: 'setup.remote.eff.env',
}) as Record<string, string>;

/** Режим отрисовки окна (WebKitGTK на Linux, `ui.renderMode`): действует после перезапуска окна. */
function RenderModeCard({ remote }: { remote: boolean }) {
  const { notify } = useDesk();
  const view = useApi<RenderModeView>('/api/ui/render-mode');
  const [saved, setSaved] = useState<RenderModeView | null>(null);
  const v = saved ?? view.data;
  if (!v) return null;
  const save = async (mode: RenderMode) => {
    try {
      setSaved(await api<RenderModeView>('/api/ui/render-mode', { json: { mode } }));
    } catch (e) {
      notify(errorText(e), 'error');
    }
  };
  const r = v.running;
  return (
    <section className="card">
      <h2 className="card-title">{t('setup.remote.window')}</h2>
      {remote && <p className="muted small">{t('setup.remote.windowRemote')}</p>}
      <label className="render-mode">
        <span>{t('setup.remote.renderMode')}</span>
        <select
          className="select"
          value={v.setting}
          onChange={(e) => void save(e.target.value as RenderMode)}
        >
          {RENDER_MODES.map(([value, key]) => (
            <option
              key={value}
              value={value}
            >
              {t(key)}
            </option>
          ))}
        </select>
        <span className="muted small">{t('setup.remote.afterRestart')}</span>
      </label>
      <p className="muted small">
        {t('setup.remote.renderHint')}
      </p>
      <p className="muted small">
        {r
          ? t('setup.remote.nowRunning', {
              effective: EFFECTIVE_TEXT[r.effective] ?? r.effective,
              reason: r.reason,
              vars: r.set.length ? `, ${r.set.map(([k, x]) => `${k}=${x}`).join(' ')}` : '',
              anim: r.smooth ? t('setup.remote.animSmooth') : t('setup.remote.animLight'),
            })
          : remote
            ? t('setup.remote.notRunningRemote')
            : t('setup.remote.notRunningLocal')}
        {r && r.setting !== v.setting ? t('setup.remote.newMode') : ''}
      </p>
    </section>
  );
}
