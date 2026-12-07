// Service worker S.L.V.S.: установка на главный экран и push-уведомления.
// Данные не кэшируем: панель работает только при связи с ПК.

self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));

// Пустой обработчик: сеть как обычно, но браузер видит, что приложение можно установить.
self.addEventListener('fetch', () => {});

const BY_LABEL = { pc: 'на ПК', phone: 'на телефоне', ui: 'в панели', chat: 'в чате' };
const STATE_LABEL = { allowed: 'Разрешено', denied: 'Отклонено', answered: 'Отвечено', expired: 'Больше не ждёт' };
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Открыта ли панель на экране: тогда браузер не требует показывать уведомление на каждый push. */
async function pageVisible() {
  const list = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
  return list.some((c) => c.visibilityState === 'visible');
}

/**
 * Запрос решён (на ПК, в чате, на другом телефоне) или истёк: закрываем его уведомление.
 *
 * Браузеры требуют, чтобы push показывал уведомление (userVisibleOnly). Chrome прощает немного
 * «тихих» push, а потом сам показывает «Сайт обновлён в фоне»; Safari после нескольких тихих
 * push отзывает подписку. Поэтому: если на экране остались другие наши уведомления или открыта
 * панель — просто закрываем; иначе на месте старого (тот же tag, без звука и кнопок) на несколько
 * секунд показываем «Разрешено на ПК» и закрываем и его.
 */
async function closeApproval(data) {
  const tag = data.tag || `approval-${data.id}`;
  const old = await self.registration.getNotifications({ tag });
  old.forEach((n) => n.close());
  const others = await self.registration.getNotifications();
  if (others.length > 0 || (await pageVisible())) return;
  await self.registration.showNotification(data.title || 'Решено', {
    body: data.body || '',
    tag,
    silent: true,
    icon: '/icon-192.png',
    badge: '/icon-192.png',
    data: { url: data.url || '#/tasks' },
  });
  await sleep(4000);
  (await self.registration.getNotifications({ tag })).forEach((n) => n.close());
}

function showApproval(data) {
  const max = typeof Notification !== 'undefined' && Notification.maxActions ? Notification.maxActions : 2;
  return self.registration.showNotification(data.title || 'S.L.V.S.', {
    body: data.body || '',
    tag: data.tag || `approval-${data.id}`,
    renotify: true,
    requireInteraction: data.requireInteraction !== false,
    icon: '/icon-192.png',
    badge: '/icon-192.png',
    actions: (data.actions || []).slice(0, max),
    data: { url: data.url || '#/tasks', approvalId: data.id, kind: data.kind },
  });
}

self.addEventListener('push', (event) => {
  let data = {};
  try {
    data = event.data ? event.data.json() : {};
  } catch {
    data = { body: event.data ? event.data.text() : '' };
  }
  if (data.type === 'approval') {
    event.waitUntil(showApproval(data));
    return;
  }
  if (data.type === 'approval-resolved') {
    event.waitUntil(closeApproval(data));
    return;
  }
  event.waitUntil(
    self.registration.showNotification(data.title || 'S.L.V.S.', {
      body: data.body || '',
      tag: data.tag,
      renotify: true,
      icon: '/icon-192.png',
      badge: '/icon-192.png',
      // Куратор показал картинку (show_image): превью в уведомлении, где браузер это умеет (Chrome на Android).
      ...(data.image ? { image: data.image } : {}),
      data: { url: data.url || '#/tasks' },
    }),
  );
});

/** Кнопка «Разрешить» / «Отклонить»: решение уходит на ПК с cookie устройства (same-origin). */
async function decide(id, decision, notification) {
  const url = notification.data?.url || '#/tasks';
  const tag = `approval-${id}`;
  let reply = null;
  let failure = '';
  try {
    const res = await fetch(`/api/approvals/${encodeURIComponent(id)}/decide`, {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ decision, by: 'phone' }),
    });
    reply = await res.json().catch(() => null);
    if (!res.ok) failure = reply?.error || `HTTP ${res.status}`;
  } catch {
    failure = 'ПК не отвечает (Tailscale?)';
  }
  if (!failure && reply && !reply.already) return;
  const title = failure
    ? 'Не получилось ответить'
    : reply.state === 'expired'
      ? 'Запрос уже не ждёт'
      : `Уже решено ${BY_LABEL[reply.by] || ''}`.trim() + (STATE_LABEL[reply.state] ? `: ${STATE_LABEL[reply.state].toLowerCase()}` : '');
  await self.registration.showNotification(title, {
    body: failure ? `${failure}. Нажмите, чтобы открыть панель.` : notification.body,
    tag,
    silent: !failure,
    icon: '/icon-192.png',
    badge: '/icon-192.png',
    data: { url },
  });
  if (!failure) {
    await sleep(4000);
    (await self.registration.getNotifications({ tag })).forEach((n) => n.close());
  }
}

// Нажатие на уведомление открывает панель на нужной задаче или агенте.
self.addEventListener('notificationclick', (event) => {
  event.notification.close();
  const approvalId = event.notification.data?.approvalId;
  if (approvalId && (event.action === 'allow' || event.action === 'deny' || event.action === 'allow_always')) {
    event.waitUntil(decide(approvalId, event.action, event.notification));
    return;
  }
  const target = new URL('/' + (event.notification.data?.url || '#/tasks'), self.location.origin).href;
  event.waitUntil(
    self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((list) => {
      for (const client of list) {
        if (new URL(client.url).origin === self.location.origin) {
          return client.focus().then((c) => (c && 'navigate' in c ? c.navigate(target) : c));
        }
      }
      return self.clients.openWindow(target);
    }),
  );
});
