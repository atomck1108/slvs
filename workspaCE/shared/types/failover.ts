// Типы API: автоматическое переключение моделей. Все импортируются через shared/types.ts.

export type FailoverRole = 'default' | 'curator' | 'task';

export interface FailoverChain {
  role: FailoverRole;
  /** Модели и группы (`cursor/*`, `bothub/*`, `claude/*`, `*`) по порядку. */
  chain: string[];
  /** `saved` — задана в панели, `config` — `models.fallback`, `auto` — встроенная. */
  source: 'saved' | 'config' | 'auto';
  /** Раскрытая цепочка: `reason` — почему модель сейчас не годится. */
  expanded: { id: string; reason: string | null }[];
  /** Владелец поставил BotHub в эту цепочку сам: оплата по факту ей разрешена без `allowPaid`. */
  paidConsent?: boolean;
  /** В цепочке есть BotHub (`bothub/*` или `bothub/<id>`). */
  hasBothub?: boolean;
}

export interface FailoverEvent {
  at: string;
  sessionId: string;
  sdkSessionId?: string | null;
  title: string;
  projectId: string;
  taskId: string | null;
  role: FailoverRole;
  from: string | null;
  to: string | null;
  reason: string;
  /** `switch` — переключено, `return` — вернулась на свою, `none` — не на что, `capped` — много за час. */
  kind: 'switch' | 'return' | 'none' | 'capped';
  restarted: boolean;
}

export interface FailoverSwitched {
  sessionId: string;
  sdkSessionId: string | null;
  projectId: string;
  taskKey: string | null;
  role: FailoverRole;
  title: string;
  preferred: string | null;
  current: string | null;
  reason: string;
  kind: string;
  at: string;
}

export interface FailoverView {
  enabled: boolean;
  returnToPreferred: boolean;
  maxSwitchesPerHour: number;
  allowPaid: boolean;
  defaultChain: string[];
  chains: FailoverChain[];
  switched: FailoverSwitched[];
  events: FailoverEvent[];
  cooldowns: Record<string, { until: string; reason: string }>;
}

// ---------- MCP и скиллы проекта (только Rust-сервер, `project_mcp/`, `project_skills.rs`) ----------
