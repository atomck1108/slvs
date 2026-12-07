import { useCallback, useState } from 'react';
import { useDeskEvents } from '../../api.ts';

/** Счётчик перезапроса MCP проекта: растёт на `bump` и на событие `mcp-changed` этого проекта. */
export function useMcpTick(projectId: string): [number, () => void] {
  const [tick, setTick] = useState(0);
  const bump = useCallback(() => setTick((t) => t + 1), []);
  useDeskEvents((e) => {
    if (e.type === 'mcp-changed' && e.project === projectId) bump();
  });
  return [tick, bump];
}
