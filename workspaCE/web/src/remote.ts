import { api } from './api.ts';

/** Название устройства для списка на ПК: модель из user agent, если браузер её отдаёт. */
export function deviceLabel(): string {
  const ua = navigator.userAgent;
  const model = /Android [\d.]+; ([^;)]+)/.exec(ua)?.[1]?.trim();
  if (model && model !== 'K') return model;
  if (/Android/.test(ua)) return 'Android';
  if (/iPhone|iPad/.test(ua)) return 'iPhone';
  return 'Браузер';
}

/** Код из ссылки QR (#pair=КОД): забираем и сразу убираем из адресной строки. */
export function takePairCode(): string | null {
  const m = /^#pair=([A-Za-z0-9]+)/.exec(location.hash);
  if (!m) return null;
  history.replaceState(null, '', `${location.pathname}#/tasks`);
  return m[1];
}

export async function pairDevice(code: string): Promise<void> {
  await api('/api/pair', { json: { code, label: deviceLabel() } });
}

// ---------- push ----------

function urlBase64ToUint8Array(base64: string): Uint8Array<ArrayBuffer> {
  const padded = (base64 + '='.repeat((4 - (base64.length % 4)) % 4)).replace(/-/g, '+').replace(/_/g, '/');
  const raw = atob(padded);
  const out = new Uint8Array(new ArrayBuffer(raw.length));
  for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
  return out;
}

export function pushSupported(): boolean {
  return window.isSecureContext && 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;
}

export async function currentPushSubscription(): Promise<PushSubscription | null> {
  if (!pushSupported()) return null;
  const reg = await navigator.serviceWorker.ready;
  return reg.pushManager.getSubscription();
}

export async function enablePush(publicKey: string): Promise<void> {
  if (!pushSupported()) throw new Error('Уведомления работают только по HTTPS (адрес Tailscale) или на самом ПК');
  const permission = await Notification.requestPermission();
  if (permission !== 'granted') throw new Error('Уведомления запрещены в настройках браузера для этого сайта');
  const reg = await navigator.serviceWorker.ready;
  const subscription =
    (await reg.pushManager.getSubscription()) ??
    (await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: urlBase64ToUint8Array(publicKey) }));
  await api('/api/push/subscribe', { json: { subscription: subscription.toJSON() } });
}

export async function disablePush(): Promise<void> {
  const sub = await currentPushSubscription();
  if (!sub) return;
  await api('/api/push/unsubscribe', { json: { endpoint: sub.endpoint } }).catch(() => {});
  await sub.unsubscribe();
}
