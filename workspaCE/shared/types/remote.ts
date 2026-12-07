// Типы API: удалённый доступ (телефон). Все импортируются через shared/types.ts.

export interface DeviceInfo {
  id: string;
  label: string;
  createdAt: string;
  lastSeen: string | null;
  lastIp: string | null;
}

export interface TailscaleStatus {
  installed: boolean;
  running: boolean;
  /** Имя ПК в tailnet: pc.tail1234.ts.net */
  dnsName: string | null;
  /** https-адрес панели через tailscale serve, если включён. */
  serveUrl: string | null;
  message: string;
}

export interface RemoteStatus {
  enabled: boolean;
  port: number;
  /** Адреса в домашней сети: http://192.168.1.5:4318 */
  lanUrls: string[];
  tailscale: TailscaleStatus;
  devices: DeviceInfo[];
  pairing: { expiresAt: string } | null;
  push: { subscriptions: number };
}

/** Кто смотрит панель: окно на ПК (локально) или привязанное устройство. */
export interface ClientInfo {
  remote: boolean;
  device: DeviceInfo | null;
  pushKey: string | null;
}

// ---------- лимиты подписок (CLIProxy) ----------
