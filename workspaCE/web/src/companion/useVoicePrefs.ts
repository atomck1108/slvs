// Голос компаньона на этом устройстве (вкл/выкл, громкость): localStorage, общий для вкладок.
import { useCallback, useSyncExternalStore } from 'react';

import { loadPrefs, PREFS_EVENT, savePrefs, VOICE_PREFS_KEY, type VoicePrefs } from './voice.ts';

let cache: { raw: string | null; prefs: VoicePrefs } | null = null;

function snapshot(): VoicePrefs {
  let raw: string | null = null;
  try {
    raw = localStorage.getItem(VOICE_PREFS_KEY);
  } catch {
    raw = null;
  }
  if (!cache || cache.raw !== raw) cache = { raw, prefs: loadPrefs() };
  return cache.prefs;
}

function subscribe(cb: () => void): () => void {
  const onStorage = (e: StorageEvent) => {
    if (e.key === VOICE_PREFS_KEY) cb();
  };
  window.addEventListener('storage', onStorage);
  window.addEventListener(PREFS_EVENT, cb);
  return () => {
    window.removeEventListener('storage', onStorage);
    window.removeEventListener(PREFS_EVENT, cb);
  };
}

export function useVoicePrefs(): [VoicePrefs, (p: VoicePrefs) => void] {
  const prefs = useSyncExternalStore(subscribe, snapshot, snapshot);
  const set = useCallback((p: VoicePrefs) => savePrefs(p), []);
  return [prefs, set];
}
