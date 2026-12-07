// Типы API: лимиты подписок и остановка Claude на пороге. Все импортируются через shared/types.ts.

export interface LimitWindow {
  /** 0–1 */
  utilization: number | null;
  status: string | null;
  resetAt: string | null;
}

export interface LimitAccount {
  id: string;
  label: string;
  provider: string;
  disabled: boolean;
  /** Неудачных запросов подряд по данным прокси. */
  failed: number;
  cooldowns: { model: string | null; until: string | null }[];
  status: string | null;
  /** Какое окно сейчас ограничивает: five_hour или seven_day. */
  representative: string | null;
  fiveHour: LimitWindow;
  sevenDay: LimitWindow;
  /** Прочие окна: недельные по модели (`7d_opus`…), только Rust-сервер. */
  otherWindows?: (LimitWindow & { key: string })[];
  overage: { status: string | null; reason: string | null };
  /** Когда прокси последний раз видел эти цифры (они приходят с ответами модели). */
  observedAt: string | null;
  /** Запросы за последний час по 10 минут. */
  recent: { time: string; success: number; failed: number }[];
  /** CLIProxy цифр не прислал (после перезапуска) — показаны последние известные; observedAt — когда они были живыми. Только Rust-сервер. */
  stale?: boolean;
}

export interface LimitsInfo {
  ok: boolean;
  error: string | null;
  observedAt: string | null;
  accounts: LimitAccount[];
}

// ---------- остановка Claude на пороге лимита (только Rust-сервер) ----------

export interface ClaudeStopHit {
  window: string;
  label: string;
  percent: number;
  resetAt: string | null;
}

export interface ClaudeStopAccount {
  id: string;
  label: string;
  /** stopped — выключена в CLIProxy; gate — CLIProxy не дал выключить, стоят только чаты панели. */
  state: 'ok' | 'stopped' | 'gate' | 'owner_disabled' | 'snoozed';
  top: ClaudeStopHit | null;
  resumeAt: string | null;
  snoozeUntil: string | null;
  proxyError: string | null;
}

export interface ClaudeStopPending {
  sessionId: string;
  sdkSessionId: string | null;
  projectId: string;
  title: string;
  model: string | null;
  kind: 'interrupted' | 'blocked';
  message: { displayText: string } | null;
  at: string;
}

/** `GET /api/claude/busy` — агенты и кураторы, у которых сейчас идёт ход (нагрузка в моменте). */
export interface BusyStatus {
  total: number;
  projects: { projectId: string; name: string; agents: number; curators: number }[];
}

/** `GET /api/claude/stop`. */
export interface ClaudeStopStatus {
  enabled: boolean;
  stopAt: number;
  stopped: boolean;
  until: string | null;
  since: string | null;
  fallbackModel: string | null;
  autoResume: boolean;
  accounts: ClaudeStopAccount[];
  queue: ClaudeStopPending[];
  resuming: boolean;
}

// ---------- расход BotHub и Cursor (только Rust-сервер) ----------
