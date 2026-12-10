// Кто отвечает в сессии: семейство модели (как `provider_of` в desk-server/src/models/provider.rs).
// Шапка, статус, подписи в ленте и список сессий пишут его вместо «Claude»; «Claude Code» как
// название CLI-инструмента остаётся как есть.
import { createContext, useContext } from 'react';
import type { ModelEntry } from '../../shared/types.ts';
import { t } from './i18n/index.ts';

export type Family = 'claude' | 'openai' | 'gemini' | 'cursor' | 'bothub' | 'qwen' | 'grok' | 'kimi' | 'other';

const BY_ID: [string, Family][] = [
  ['claude', 'claude'],
  ['opus', 'claude'],
  ['sonnet', 'claude'],
  ['haiku', 'claude'],
  ['gpt', 'openai'],
  ['codex', 'openai'],
  ['o1', 'openai'],
  ['o3', 'openai'],
  ['o4', 'openai'],
  ['chatgpt', 'openai'],
  ['gemini', 'gemini'],
  ['gemma', 'gemini'],
  ['qwen', 'qwen'],
  ['grok', 'grok'],
  ['kimi', 'kimi'],
  ['moonshot', 'kimi'],
];

const FAMILIES = new Set<string>(['claude', 'openai', 'gemini', 'cursor', 'bothub', 'qwen', 'grok', 'kimi', 'other']);

/** Семейство модели: из списка CLIProxy, если модель в нём есть, иначе по id (как на сервере).
 * Без модели — модель Claude Code по умолчанию, то есть Claude. */
export function modelFamily(model: string | null | undefined, models?: ModelEntry[]): Family {
  const id = (model ?? '').trim();
  if (!id || id === 'default') return 'claude';
  const known = models?.find((m) => m.id === id)?.provider;
  if (known && FAMILIES.has(known)) return known as Family;
  const lower = id.toLowerCase();
  const slash = lower.indexOf('/');
  if (slash > 0) {
    const route = lower.slice(0, slash);
    if (route === 'cursor' || route === 'bothub') return route;
  }
  const tail = lower.slice(lower.lastIndexOf('/') + 1);
  for (const [prefix, family] of BY_ID) if (tail.startsWith(prefix)) return family;
  return 'other';
}

/** Маршрут (кто платит): префикс плагина CLIProxy — `bothub/…` (оплата по факту), `cursor/…` (квота
 * Cursor); `null` — учётка самого провайдера (у Claude — подписка). Как `route_of` на сервере. */
export function modelRoute(model: string | null | undefined, models?: ModelEntry[]): 'bothub' | 'cursor' | null {
  const id = (model ?? '').trim().toLowerCase();
  const known = models?.find((m) => m.id.toLowerCase() === id)?.provider;
  if (known === 'bothub' || known === 'cursor') return known;
  const slash = id.indexOf('/');
  const route = slash > 0 ? id.slice(0, slash) : '';
  return route === 'bothub' || route === 'cursor' ? route : null;
}

/** Семейство самой модели без маршрута (`bothub/claude-…` — Claude): для значка и подписи. */
export function modelKind(model: string | null | undefined, models?: ModelEntry[]): Family {
  const id = (model ?? '').trim();
  if (!id || id === 'default') return 'claude';
  const route = modelRoute(id, models);
  const tail = id.toLowerCase().slice(id.lastIndexOf('/') + 1);
  if (!route) return modelFamily(id, models);
  for (const [prefix, family] of BY_ID) if (tail.startsWith(prefix)) return family;
  return route;
}

/** Ход этой модели платится подпиской Claude — только его касается остановка на 95 %
 * (как `is_claude_subscription` на сервере). Любой префикс маршрута (`bothub/claude-…`,
 * `cursor/claude-…`, `anthropic/claude-…` из ответа BotHub) — мимо подписки. */
export function isClaudeSubscription(model: string | null | undefined): boolean {
  const m = (model ?? '').trim().toLowerCase();
  if (!m || m === 'default' || m === 'opusplan') return true;
  if (m.includes('/')) return false;
  return ['claude', 'opus', 'sonnet', 'haiku'].some((p) => m.startsWith(p));
}

/** Подпись «кто отвечает»: семейство и маршрут — «Claude · Bothub», «OpenAI · Cursor»; без маршрута —
 * семейство («Claude», «OpenAI»); неизвестная модель BotHub — «Bothub». */
export function agentLabel(model: string | null | undefined, models: ModelEntry[] | undefined, label: (provider: string) => string): string {
  const route = modelRoute(model, models);
  const kind = modelKind(model, models);
  if (route && kind !== route && kind !== 'other') return `${label(kind)} · ${label(route)}`;
  return agentName(route ?? modelFamily(model, models), label);
}

/** Подпись агента; `label` — `providerLabel` из ModelPicker. Неизвестное семейство — «Агент». */
export function agentName(family: Family, label: (provider: string) => string): string {
  return family === 'other' ? t('chat.agent.other') : label(family);
}

/** Имя агента текущей сессии для подписей в ленте («Claude спрашивает», «OpenAI предлагает план»). */
export const AgentContext = createContext('Claude');

export function useAgentName(): string {
  return useContext(AgentContext);
}

/** Заметка сервера «Сессия продолжена: Claude помнит…» — с семейством модели сессии вместо «Claude». */
export function noticeText(text: string, agent: string): string {
  return text.replace(/^Сессия продолжена: Claude помнит/, `Сессия продолжена: ${agent} помнит`); // i18n-ok: server note text
}
