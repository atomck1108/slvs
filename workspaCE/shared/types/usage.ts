// Типы API: расход BotHub и Cursor. Все импортируются через shared/types.ts.

import type { ProviderExhausted } from './session.ts';

/** Запрос к BotHub через прослойку /relay/bothub/v1 (строка DATA_DIR/usage/bothub-YYYY-MM.jsonl). */
export interface BothubUsageRecord {
  ts: string;
  model?: string;
  upstreamModel?: string;
  provider?: string;
  endpoint: string;
  stream: boolean;
  status: number;
  complete: boolean;
  durationMs: number;
  promptTokens?: number;
  completionTokens?: number;
  totalTokens?: number;
  cachedTokens?: number;
  cacheWriteTokens?: number;
  reasoningTokens?: number;
  /** usage.cost — единица в документации BotHub не названа. */
  cost?: number;
  /** usage.bothub.caps — капсы. */
  caps?: number;
  isByok?: boolean;
  id?: string;
  session?: string;
  sdkSession?: string;
  project?: string;
  /** header — по X-Claude-Code-Session-Id, single — единственная сессия bothub/*, project — только проект, none — не определено. */
  attribution: 'header' | 'single' | 'project' | 'none';
}

export interface BothubTotals {
  requests: number;
  cost: number;
  withCost: number;
  caps: number;
  withCaps: number;
  promptTokens: number;
  completionTokens: number;
}

export interface BothubGroup extends BothubTotals {
  key: string;
  label: string;
}

export interface BothubUsageSummary {
  costLabel: string;
  capsLabel: string;
  modelPrefix: string;
  relayPath: string;
  dataDir: string;
  today: BothubTotals;
  week: BothubTotals;
  month: BothubTotals;
  byProject: BothubGroup[];
  byModel: BothubGroup[];
  recent: BothubUsageRecord[];
  lastAt: string | null;
  /** null — адрес баланса выключен или ключа BotHub ещё нет. */
  balance: { caps: number | null; error: string | null; at: string } | null;
  /** Порог баланса `bothubUsage.minBalance` (капсы). */
  minBalance?: number | null;
  /** Баланс относительно порога: low — BotHub считается исчерпанным, warn — ниже двойного порога. */
  balanceLevel?: 'ok' | 'warn' | 'low' | null;
  /** BotHub исчерпан: модели BotHub недоступны, пока удачный запрос или баланс не снимут отметку. */
  exhausted?: ProviderExhausted | null;
}

/** Ход модели Cursor (строка DATA_DIR/usage/cursor-YYYY-MM.jsonl). */
export interface CursorUsageRecord {
  ts: string;
  model?: string;
  session: string;
  sdkSession?: string;
  project: string;
  resultId: string;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
}

export interface TokenTotals {
  turns: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  totalTokens: number;
}

export interface TokenGroup extends TokenTotals {
  key: string;
  label: string;
}

export interface CursorUsageSummary {
  modelPrefix: string;
  /** Календарный месяц: квота Cursor сбрасывается помесячно. */
  month: TokenTotals;
  monthStart: string;
  monthEnd: string;
  today: TokenTotals;
  week: TokenTotals;
  byProject: TokenGroup[];
  byModel: TokenGroup[];
  recent: CursorUsageRecord[];
  /** cursor.monthlyTokens из конфига; null — без полосы. */
  monthlyTokens: number | null;
  dataDir: string;
}

/** GET /api/usage/session?ids=… */
export interface SessionUsage {
  bothub: { records: BothubUsageRecord[]; costLabel: string; capsLabel: string; modelPrefix: string };
  cursor: { records: CursorUsageRecord[]; modelPrefix: string };
}
