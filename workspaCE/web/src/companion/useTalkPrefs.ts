// Разговор голосом на этом устройстве (вкл/выкл): localStorage, общий для вкладок.
import { useCallback, useSyncExternalStore } from 'react';

import { loadTalkPrefs, saveTalkPrefs, TALK_PREFS_EVENT, TALK_PREFS_KEY, type TalkPrefs } from './talk.ts';

let cache: { raw: string | null; prefs: TalkPrefs } | null = null;

function snapshot(): TalkPrefs {
  let raw: string | null = null;
  try {
    raw = localStorage.getItem(TALK_PREFS_KEY);
  } catch {
    raw = null;
  }
  if (!cache || cache.raw !== raw) cache = { raw, prefs: loadTalkPrefs() };
  return cache.prefs;
}

function subscribe(cb: () => void): () => void {
  const onStorage = (e: StorageEvent) => {
    if (e.key === TALK_PREFS_KEY) cb();
  };
  window.addEventListener('storage', onStorage);
  window.addEventListener(TALK_PREFS_EVENT, cb);
  return () => {
    window.removeEventListener('storage', onStorage);
    window.removeEventListener(TALK_PREFS_EVENT, cb);
  };
}

export function useTalkPrefs(): [TalkPrefs, (p: TalkPrefs) => void] {
  const prefs = useSyncExternalStore(subscribe, snapshot, snapshot);
  const set = useCallback((p: TalkPrefs) => saveTalkPrefs(p), []);
  return [prefs, set];
}
