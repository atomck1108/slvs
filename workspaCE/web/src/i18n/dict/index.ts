import { board } from './board.ts';
import { chat } from './chat.ts';
import { common } from './common.ts';
import { integrations } from './integrations.ts';
import { settings } from './settings.ts';
import { setup } from './setup.ts';
import { stats } from './stats.ts';
import type { Msg } from './types.ts';

export type { Msg, Plural } from './types.ts';

/** All areas: each one a file with `ru` and `en` (keys are prefixed with the area name). */
export const AREAS = { common, board, chat, setup, settings, integrations, stats };

export const RU = { ...common.ru, ...board.ru, ...chat.ru, ...setup.ru, ...settings.ru, ...integrations.ru, ...stats.ru };
export type Key = keyof typeof RU;
export const EN: Record<Key, Msg> = { ...common.en, ...board.en, ...chat.en, ...setup.en, ...settings.en, ...integrations.en, ...stats.en };
