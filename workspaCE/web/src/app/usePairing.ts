import { useEffect, useState } from 'react';
import type { ClientInfo } from '../../../shared/types.ts';
import { errorText, useApi } from '../api.ts';
import { pairDevice, takePairCode } from '../remote.ts';

/** Кто смотрит: окно на ПК или телефон. Телефон без привязки видит только экран ввода кода. */
export function usePairing() {
  const [pairTick, setPairTick] = useState(0);
  const [pairError, setPairError] = useState<string | null>(null);
  const client = useApi<ClientInfo>('/api/remote/whoami', pairTick);
  useEffect(() => {
    const code = takePairCode();
    if (code) {
      pairDevice(code)
        .then(() => setPairTick((t) => t + 1))
        .catch((e: unknown) => setPairError(errorText(e)));
    }
    const onUnpaired = () => setPairTick((t) => t + 1);
    window.addEventListener('desk:unpaired', onUnpaired);
    return () => window.removeEventListener('desk:unpaired', onUnpaired);
  }, []);
  return { client, pairError, setPairError, setPairTick };
}
