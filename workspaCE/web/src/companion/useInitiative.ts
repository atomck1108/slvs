// Инициатива компаньона в панели: таймер, ввод владельца, видимость окна и пульс доски → движок
// `initiative.ts`. Реплики — только аватару и в журнал реплик (не в ленту куратора, без хода куратора);
// воспоминания о фактах хозяина — только аватару (в журнал реплик не пишутся: личные данные).

import { useEffect, useRef, useState } from 'react';

import type { OwnerMemory } from '../../../shared/types.ts';
import { api, useDeskEvents } from '../api.ts';
import { companion } from './bus.ts';
import { Initiative, type InitiativeConfig, type InitiativeCue, type LiveLine, type OwnerFact } from './initiative.ts';

/** Как часто проверять поводы (тишина, долгая работа, приветствие). */
const TICK_MS = 3000;
/** Живая реплика дольше — локальная фраза. */
const LIVE_TIMEOUT_MS = 15_000;

type InputListener = (e: { draft?: boolean; sent?: boolean }) => void;
const inputListeners = new Set<InputListener>();

/** Поле куратора (и нативное поле окна, где нажатия не видны странице): черновик и отправка. */
export const ownerInput = {
  draft(has: boolean) {
    for (const l of [...inputListeners]) l({ draft: has });
  },
  sent() {
    for (const l of [...inputListeners]) l({ sent: true });
  },
};

/** Набор текста: поле ввода, многострочное или редактируемый блок. */
function editable(t: EventTarget | null): boolean {
  if (!(t instanceof HTMLElement)) return false;
  if (t instanceof HTMLTextAreaElement || t.isContentEditable) return true;
  return t instanceof HTMLInputElement && !['checkbox', 'radio', 'button', 'submit', 'range', 'color', 'file'].includes(t.type);
}

function withTimeout<T>(p: Promise<T>, ms: number): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const t = setTimeout(() => reject(new Error('таймаут')), ms);
    p.then(
      (v) => {
        clearTimeout(t);
        resolve(v);
      },
      (e: unknown) => {
        clearTimeout(t);
        reject(e instanceof Error ? e : new Error(String(e)));
      },
    );
  });
}

/**
 * Инициатива аватара проекта `projectId`. `active` — аватар на экране (есть модель); `onSay` —
 * в журнал реплик. Возвращает движок: реакции доски спрашивают его, сказать ли самой.
 */
export function useInitiative(
  projectId: string,
  cfg: InitiativeConfig,
  active: boolean,
  tasks: { id: string; working: boolean; number?: number; title?: string }[] | undefined,
  onSay: (cue: InitiativeCue) => void,
) {
  const live = useRef({ projectId, onSay });
  live.current = { projectId, onSay };
  const engine = useRef<Initiative | null>(null);
  if (!engine.current) {
    engine.current = new Initiative(
      {
        store: globalThis.localStorage ?? null,
        hour: (now) => new Date(now).getHours(),
        fetchLine: (occasion, detail) => withTimeout(api<LiveLine>('/api/companion/line', { json: { project: live.current.projectId, occasion, detail } }), LIVE_TIMEOUT_MS),
        emit: (cue) => {
          companion.cue(cue);
          live.current.onSay(cue);
        },
      },
      Date.now(),
    );
  }
  const e = engine.current;
  e.cfg = { ...cfg, enabled: cfg.enabled && active };

  // Факты о хозяине из записок куратора проекта: при включении и после правок (`companion-changed`).
  const [factsTick, setFactsTick] = useState(0);
  const on = cfg.enabled && active;
  useEffect(() => {
    if (!on) {
      e.facts = [];
      return;
    }
    let alive = true;
    api<OwnerMemory>('/api/companion/memory')
      .then((m) => {
        if (alive) e.facts = m.projects.find((p) => p.id === projectId)?.facts ?? ([] as OwnerFact[]);
      })
      .catch(() => {
        // старый сервер без памяти — вспоминать нечего
      });
    return () => {
      alive = false;
    };
  }, [on, projectId, factsTick, e]);

  const workingKey = (tasks ?? []).filter((t) => t.working).map((t) => t.id).join(',');
  useEffect(() => {
    e.setWorking((tasks ?? []).map((t) => ({ id: t.id, working: t.working, label: t.number ? `#${t.number}` : (t.title ?? '') })), Date.now());
  }, [workingKey]); // eslint-disable-line react-hooks/exhaustive-deps

  useDeskEvents((ev) => {
    if (ev.type === 'companion-changed') setFactsTick((t) => t + 1);
    if (ev.type === 'board-pulse' && ev.project === projectId) {
      e.pulse(ev.task, ev.kind, ev.number ? `#${ev.number}` : ev.title, Date.now());
    }
  });

  useEffect(() => {
    const onKey = (ev: Event) => {
      if (editable(ev.target)) e.typing(Date.now());
    };
    const onPointer = () => e.touch(Date.now());
    const onVisible = () => void e.visibility(document.visibilityState === 'visible', Date.now());
    const onInput: InputListener = (x) => {
      if (x.draft !== undefined) e.draft(x.draft, Date.now());
      if (x.sent) e.touch(Date.now());
    };
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('input', onKey, true);
    document.addEventListener('pointerdown', onPointer, true);
    document.addEventListener('visibilitychange', onVisible);
    inputListeners.add(onInput);
    void e.visibility(document.visibilityState === 'visible', Date.now());
    const timer = setInterval(() => void e.tick(Date.now()), TICK_MS);
    return () => {
      clearInterval(timer);
      document.removeEventListener('keydown', onKey, true);
      document.removeEventListener('input', onKey, true);
      document.removeEventListener('pointerdown', onPointer, true);
      document.removeEventListener('visibilitychange', onVisible);
      inputListeners.delete(onInput);
    };
  }, [e]);

  return e;
}
