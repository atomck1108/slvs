// Компаньон в чате куратора — часть основного чанка: настройки, теги ответа, реакции доски.
// Сама сцена (three.js + VRM) грузится лениво (`Companion.tsx`), только когда компаньон включён и
// владелец загрузил свою модель (встроенной нет).

import { createContext, lazy, Suspense, useEffect, useMemo, useRef, useState } from 'react';

import type { ChatItem, CompanionSettings } from '../../../shared/types.ts';
import { useApi, useDeskEvents, useLocalStorage } from '../api.ts';
import { companion } from './bus.ts';
import { canDesktop, desktopWindow, startRelay } from './desktop.ts';
import type { CompanionMode } from './Companion.tsx';
import { backgroundOf, outfitSource } from './outfits.ts';
import { initiativeConfig, type Initiative, type InitiativeCue } from './initiative.ts';
import { boardReaction, workingFromChats } from './reactions.ts';
import { mergeSayLog, parseCues, sayLog, type SayEntry } from './tags.ts';
import { useInitiative } from './useInitiative.ts';
import { DEFAULT_CONFIG, type VoiceConfig } from './voice.ts';
import './Companion.css';

const LazyCompanion = lazy(() => import('./Companion.tsx'));

/** Лента вырезает теги компаньона из текста ответа (чат куратора). */
export const StripCuesContext = createContext(false);

/** Настройки компаньона; перечитываются по событию `companion-changed`. */
export function useCompanionSettings() {
  const [tick, setTick] = useState(0);
  useDeskEvents((e) => {
    if (e.type === 'companion-changed') setTick((t) => t + 1);
  });
  return useApi<CompanionSettings>('/api/companion', tick);
}

/** Движок, голос и скорость из настроек компаньона (старый сервер без поля — по умолчанию). */
export function voiceConfig(s: CompanionSettings): VoiceConfig {
  return { ...DEFAULT_CONFIG, ...(s.voice ?? {}) };
}

/** Ответ свежий (не старше 2 минут): только такие реплики звучат голосом. */
export function isFresh(ts: string | undefined, now = Date.now()): boolean {
  const t = ts ? Date.parse(ts) : Number.NaN;
  return Number.isFinite(t) && now - t < 120_000;
}

/** Новые теги из ответов куратора — компаньону (история при открытии не проигрывается). */
function useCues(items: readonly ChatItem[], session: string | null) {
  const seen = useRef<{ session: string | null; counts: Map<string, number> } | null>(null);
  useEffect(() => {
    const assistant = items.filter((i): i is Extract<ChatItem, { kind: 'assistant' }> => i.kind === 'assistant');
    if (!seen.current || seen.current.session !== session) {
      seen.current = { session, counts: new Map(assistant.map((i) => [i.id, parseCues(i.text).cues.length])) };
      return;
    }
    const counts = seen.current.counts;
    for (const it of assistant.slice(-3)) {
      const cues = parseCues(it.text, it.streaming).cues;
      const done = counts.get(it.id) ?? 0;
      // Голос — только свежим ответам: история, пришедшая после открытия ленты, не озвучивается.
      const fresh = isFresh(it.ts);
      // Новый ответ — повернуться к хозяину, даже если в нём нет тегов.
      if (fresh && !counts.has(it.id)) companion.cue({ attend: true });
      cues.slice(done).forEach((cue, i) => companion.cue({ ...cue, fromTag: true, ...(cue.say && fresh ? { sayId: `${it.id}:${done + i}` } : {}) }));
      counts.set(it.id, Math.max(done, cues.length));
    }
  }, [items, session]);
}

/**
 * Журнал реплик аватара: из ленты куратора плюс сохранённые в браузере (переживают очистку
 * контекста куратора — новая сессия начинается с пустой ленты).
 */
function useSayLog(projectId: string, items: readonly ChatItem[]): [SayEntry[], (e: SayEntry) => void] {
  const [stored, setStored] = useLocalStorage<SayEntry[]>(`desk.companion.say.${projectId}`, []);
  const fresh = useMemo(() => sayLog(items), [items]);
  const prev = Array.isArray(stored) ? stored : [];
  const merged = useMemo(() => mergeSayLog(prev, fresh), [prev, fresh]);
  const latest = useRef(merged);
  latest.current = merged;
  useEffect(() => {
    if (merged.length !== prev.length || merged[merged.length - 1]?.id !== prev[prev.length - 1]?.id) setStored(merged);
  }, [merged]); // eslint-disable-line react-hooks/exhaustive-deps
  // Реплики инициативы — только в журнал аватара (в ленте куратора их нет).
  const add = (e: SayEntry) => {
    const next = mergeSayLog(latest.current, [e]);
    latest.current = next;
    setStored(next);
  };
  return [merged, add];
}

/**
 * Реакции на доску своего проекта: работает / ждёт владельца / влита / ошибка. Влитую и упавшую задачу
 * озвучивает инициатива, если ей сейчас можно говорить; иначе — облачко реакции, как раньше. Пока
 * владелец печатает (инициатива включена), облачка реакций нет — только эмоция и движение.
 */
function useBoardReactions(projectId: string, tasks: { id: string; working: boolean }[] | undefined, initiative: Initiative) {
  const working = useRef<Set<string>>(new Set());
  const key = (tasks ?? []).filter((t) => t.working).map((t) => t.id).join(',');
  useEffect(() => {
    working.current = workingFromChats(tasks);
    companion.setBusy(working.current.size > 0);
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => () => companion.setBusy(false), []);
  useDeskEvents((e) => {
    const r = boardReaction(e, projectId, working.current);
    working.current = r.working;
    if (companion.busy !== r.working.size > 0) companion.setBusy(r.working.size > 0);
    const reaction = r.reaction;
    if (!reaction) return;
    const now = Date.now();
    if (e.type === 'board-pulse' && (e.kind === 'done' || e.kind === 'failed')) {
      const label = e.number ? `#${e.number}` : e.title;
      if (initiative.board(e.kind, label, { emotion: reaction.emotion, motion: reaction.motion }, now)) return;
    }
    if (initiative.cfg.enabled && initiative.block(now) === 'typing') companion.cue({ ...reaction, say: undefined });
    else companion.cue(reaction);
  });
}

export function CompanionDock({
  settings,
  projectId,
  items,
  session,
  tasks,
  mode,
  onMode,
  hidden = false,
}: {
  settings: CompanionSettings;
  projectId: string;
  items: readonly ChatItem[];
  session: string | null;
  tasks: { id: string; working: boolean; number?: number; title?: string }[] | undefined;
  mode: CompanionMode;
  onMode: (m: CompanionMode) => void;
  /** Компаньон на рабочем столе, а в панели спрятан: реплики считаются и уходят окну, сцены здесь нет. */
  hidden?: boolean;
}) {
  useCues(items, session);
  // Окно на рабочем столе играет то же, что и панель.
  useEffect(() => startRelay(), []);
  const model = settings.hasModel ? outfitSource(settings) : null;
  const [log, addLog] = useSayLog(projectId, items);
  // Воспоминания о фактах хозяина — только облачком: в журнал реплик (localStorage) не пишутся.
  const initiative = useInitiative(projectId, initiativeConfig(settings), !!model, tasks, (cue: InitiativeCue) => {
    if (cue.occasion !== 'remember') addLog({ id: cue.sayId, ts: new Date().toISOString(), text: cue.say });
  });
  useBoardReactions(projectId, tasks, initiative);
  if (!model || hidden) return null;
  return (
    <Suspense fallback={null}>
      <LazyCompanion
        mode={mode}
        onMode={onMode}
        model={model}
        background={backgroundOf(settings)}
        uploadedMotions={settings.uploadedMotions}
        love={settings.affection}
        levels={settings.motionLevels}
        log={log}
        voice={voiceConfig(settings)}
        chat
        touchLive={{ on: initiativeConfig(settings).live, project: projectId }}
        extraCtrl={
          canDesktop() ? (
            <button
              className="icon-btn"
              onClick={() => void desktopWindow('open').catch(() => undefined)}
              title="Вынести на рабочий стол"
              aria-label="Вынести компаньона на рабочий стол"
            >
              ⧉
            </button>
          ) : null
        }
      />
    </Suspense>
  );
}

/**
 * Режим аватара: угол или весь чат на ПК; на телефоне угла нет — свёрнутый аватар или весь чат
 * (лента поверх, поле ввода свободно). Запоминается отдельно для ПК и телефона.
 */
export function useCompanionMode(narrow: boolean): [CompanionMode, (m: CompanionMode) => void] {
  const [wide, setWide] = useLocalStorage<CompanionMode>('desk.companion.mode', 'corner');
  const [phone, setPhone] = useLocalStorage<CompanionMode>('desk.companion.mode.mobile', 'mini');
  if (narrow) return [phone === 'full' ? 'full' : 'mini', (m) => setPhone(m === 'full' ? 'full' : 'mini')];
  return [wide, setWide];
}
