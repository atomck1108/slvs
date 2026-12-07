import { useRef, useState, type RefObject } from 'react';
import { useDeskEvents } from '../api.ts';
import { afterTyping } from '../typing.ts';
import { bumpsProjectTick } from './deskTickEvents.ts';
import type { Route } from './route.ts';

/** Счётчики перечитывания по событиям панели: открытый проект, сессии, расход, обновление, диск. */
export function useDeskTicks(routeRef: RefObject<Route>) {
  const [tick, setTick] = useState(0);
  const [sessionsTick, setSessionsTick] = useState(0);
  const [usageTick, setUsageTick] = useState(0);
  const [updateTick, setUpdateTick] = useState(0);
  const [updateManualTick, setUpdateManualTick] = useState(0);
  const [diskTick, setDiskTick] = useState(0);
  const bumpTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  // Перечитывание по событиям панели ждёт конца ввода (typing.ts): иначе каждое событие во время
  // набора — рендер всего окна, запросы и кадры, отнятые у нажатых клавиш.
  useDeskEvents((event) => {
    if (event.type === 'sessions-changed') {
      afterTyping('app:sessions', () => setSessionsTick((t) => t + 1));
      return;
    }
    if (event.type === 'update-changed') {
      setUpdateTick((t) => t + 1);
      if (event.manual) setUpdateManualTick((t) => t + 1);
      return;
    }
    // Списки проектов перечитывает useProjectsTick; открытый проект — ниже, общим счётчиком.
    if (event.type === 'disk-changed') {
      setDiskTick((t) => t + 1);
      return;
    }
    if (event.type === 'bothub-usage' || event.type === 'cursor-usage' || event.type === 'provider-health') {
      afterTyping('app:usage', () => setUsageTick((t) => t + 1));
      return;
    }
    // Только события доски и задач открытого проекта (deskTickEvents.ts).
    if (!bumpsProjectTick(event, routeRef.current.project)) return;
    // Пачку изменений (Claude правит несколько файлов) сводим в одну перезагрузку.
    clearTimeout(bumpTimer.current);
    bumpTimer.current = setTimeout(() => afterTyping('app:tick', () => setTick((t) => t + 1)), 400);
  });

  return { tick, setTick, sessionsTick, usageTick, setUsageTick, updateTick, updateManualTick, diskTick };
}
