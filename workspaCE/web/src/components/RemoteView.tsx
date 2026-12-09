import { useEffect, useState } from 'react';
import type { ClientInfo, RemoteStatus } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { copyText, useDesk } from '../desk.ts';
import { dateTime, relativeTime } from '../format.ts';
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
          <h1>{client?.remote ? 'Это устройство' : 'Телефон'}</h1>
          <p className="muted">
            {client?.remote
              ? `Подключено к панели на ПК как «${client.device?.label ?? 'устройство'}». Всё выполняется на ПК.`
              : 'Та же панель на телефоне: проекты, задачи, Claude и доска агентов. Работает всё на этом ПК.'}
          </p>
        </div>
      </header>
      <PushCard client={client} />
      <RemoteAccess selfId={client?.remote ? (client.device?.id ?? null) : null} />
      <RenderModeCard remote={Boolean(client?.remote)} />
      <section className="card">
        <h2 className="card-title">Версия S.L.V.S.</h2>
        <p className="muted">
          Новые коммиты в клоне исходников приложение проверяет само при старте и раз в 30 минут; о новой версии скажет
          плашка сверху{client?.remote ? ' — обновить можно и отсюда' : ''}. В Telegram — карточка с кнопкой «Обновить» и
          команда /update.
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
        notify('Уведомления включены', 'ok');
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
      notify(r.sent ? 'Тестовое уведомление отправлено' : `Не отправлено${r.failed.length ? `: ${r.failed[0]}` : ''}`, r.sent ? 'ok' : 'error');
    } catch (e) {
      notify(errorText(e), 'error');
    }
  };

  return (
    <section className="card">
      <h2 className="card-title">
        <Icon name="bell" /> Уведомления
      </h2>
      <p className="muted small">Когда Claude ждёт разрешения или ответа и когда агент на доске ждёт тебя или вышел.</p>
      {!pushSupported() ? (
        <p className="small">
          В этом окне уведомления недоступны: нужен HTTPS. На телефоне откройте панель по адресу Tailscale (https://…ts.net) и включите
          здесь.
        </p>
      ) : (
        <div className="remote-actions">
          <button
            className={`btn ${enabled ? '' : 'primary'}`}
            disabled={busy || enabled === null}
            onClick={() => void toggle()}
          >
            {enabled ? 'Выключить уведомления' : 'Включить уведомления'}
          </button>
          {enabled && (
            <button
              className="btn ghost"
              onClick={() => void test()}
            >
              Проверить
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
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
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
          <Icon name="phone" /> Подключить телефон
        </h2>
        {s && !s.enabled && (
          <div className="banner warn">
            <Icon name="alert" />
            <span>Удалённый вход не запущен: порт {s.port} занят или выключен в настройках.</span>
          </div>
        )}
        <p className="muted small">
          Нажмите кнопку и отсканируйте QR камерой нового устройства (или введите код на нём). Код одноразовый и действует 10 минут. После
          привязки устройство заходит само, без паролей.
        </p>
        <div className="remote-actions">
          <button
            className="btn primary"
            disabled={busy !== null || !s?.enabled}
            onClick={() => void run('pair', async () => setPair(await api<PairCode>('/api/remote/pair-code', { json: {} })))}
          >
            {pair ? 'Новый код' : 'Показать QR'}
          </button>
        </div>
        {pair && left > 0 && (
          <div className="pair-box">
            <div className="pair-code">
              Код: <code>{pair.code}</code> · осталось {Math.floor(left / 60)}:{String(left % 60).padStart(2, '0')}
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
              <p className="muted small">Пока есть только домашний адрес: вне дома и для уведомлений нужен Tailscale (ниже).</p>
            )}
          </div>
        )}
        {pair && left === 0 && <p className="muted small">Код истёк — покажите новый.</p>}
      </section>

      <section className="card">
        <h2 className="card-title">
          <Icon name="shield" /> Вне дома: Tailscale
        </h2>
        <p className="small">{s?.tailscale.message ?? 'Проверяю…'}</p>
        {s && !s.tailscale.installed && (
          <ol className="steps-list small">
            <li>
              На ПК: <code>sudo pacman -S tailscale</code>, затем <code>sudo systemctl enable --now tailscaled</code>
            </li>
            <li>
              <code>sudo tailscale up</code> — откроется вход в учётку Tailscale
            </li>
            <li>
              <code>sudo tailscale set --operator=$USER</code> — чтобы панель могла включить HTTPS-адрес
            </li>
            <li>На телефон — Tailscale из Google Play, войти той же учёткой</li>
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
                  Выключить
                </button>
              </>
            ) : (
              <button
                className="btn primary"
                disabled={busy !== null}
                onClick={() => void run('ts-on', () => api('/api/remote/tailscale', { json: { enable: true } }))}
              >
                {busy === 'ts-on' && <span className="spinner small" />} Включить HTTPS-адрес в tailnet
              </button>
            )}
          </div>
        )}
        <p className="muted small">
          Адрес виден только твоим устройствам в Tailscale, в интернет панель не публикуется. Дома без Tailscale:{' '}
          {s?.lanUrls.join(', ') || '—'} (без HTTPS: работает в браузере, но без установки на экран и уведомлений).
        </p>
      </section>

      <section className="card">
        <h2 className="card-title">Привязанные устройства</h2>
        {s?.devices.length ? (
          <ul className="device-list">
            {s.devices.map((d) => (
              <li key={d.id}>
                <div>
                  <strong>{d.label}</strong>
                  {d.id === selfId && <span className="chip tiny accent">это устройство</span>}
                  <div
                    className="muted small"
                    title={dateTime(d.lastSeen)}
                  >
                    привязано {relativeTime(d.createdAt)} · заходило {relativeTime(d.lastSeen) || 'никогда'}
                    {d.lastIp ? ` · ${d.lastIp}` : ''}
                  </div>
                </div>
                <button
                  className="btn small danger"
                  disabled={busy !== null}
                  onClick={() => {
                    const self = d.id === selfId;
                    const ask = self
                      ? `Отвязать это устройство («${d.label}»)? Панель здесь сразу закроется; снова войти — только по новому коду привязки.`
                      : `Отозвать «${d.label}»? Устройство сразу потеряет доступ.`;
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
                  {d.id === selfId ? 'Отвязать' : 'Отозвать'}
                </button>
              </li>
            ))}
          </ul>
        ) : (
          <p className="muted small">Пока ни одного.</p>
        )}
        <p className="muted small">Уведомления подписаны: {s?.push.subscriptions ?? 0}.</p>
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
          Это устройство ещё не привязано. На ПК (или на уже привязанном телефоне) откройте «Телефон» → «Показать QR» и отсканируйте код камерой или введите его здесь.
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
            placeholder="Код с ПК"
            autoCapitalize="characters"
            autoComplete="one-time-code"
            aria-label="Код привязки"
          />
          <button
            className="btn primary"
            disabled={busy || code.trim().length < 6}
          >
            Привязать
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

const RENDER_MODES: [RenderMode, string][] = [
  ['auto', 'Авто'],
  ['dmabuf-off', 'Без DMA-BUF'],
  ['compositing-off', 'Без композитинга'],
  ['system', 'Как в системе'],
];

const EFFECTIVE_TEXT: Record<string, string> = {
  'dmabuf-off': 'без DMA-BUF',
  'compositing-off': 'без композитинга',
  system: 'как в системе',
  env: 'по переменным окружения',
};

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
      <h2 className="card-title">Окно на ПК</h2>
      {remote && <p className="muted small">Настройка окна S.L.V.S. на компьютере — на этом устройстве ничего не меняет.</p>}
      <label className="render-mode">
        <span>Режим отрисовки</span>
        <select
          className="select"
          value={v.setting}
          onChange={(e) => void save(e.target.value as RenderMode)}
        >
          {RENDER_MODES.map(([value, text]) => (
            <option
              key={value}
              value={value}
            >
              {text}
            </option>
          ))}
        </select>
        <span className="muted small">после перезапуска</span>
      </label>
      <p className="muted small">
        Авто — без DMA-BUF на драйвере NVIDIA (с ним WebKitGTK рисует медленно или мерцает), иначе как в системе. Переменные
        WEBKIT_DISABLE_*, заданные вручную, важнее настройки (автообновление их не наследует).
      </p>
      <p className="muted small">
        {r
          ? `Сейчас: ${EFFECTIVE_TEXT[r.effective] ?? r.effective} (${r.reason})${r.set.length ? `, ${r.set.map(([k, x]) => `${k}=${x}`).join(' ')}` : ''}. Анимации: ${r.smooth ? 'плавные, на частоте экрана' : 'экономные (спиннеры шагами)'}.`
          : remote
            ? 'Окно S.L.V.S. на ПК сейчас не запущено (или это не Linux).'
            : 'Действует только в окне S.L.V.S. на Linux; эта страница открыта не в нём.'}
        {r && r.setting !== v.setting ? ' Новый режим — после перезапуска окна.' : ''}
      </p>
    </section>
  );
}
