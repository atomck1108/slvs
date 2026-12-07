import { useState } from 'react';
import { errorText } from '../../api.ts';
import type { Tone } from './types.ts';

export function Chip({ tone, children }: { tone: Tone; children: React.ReactNode }) {
  return <span className={`cpx-chip cpx-${tone}`}>{children}</span>;
}

export function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="cpx-row">
      <span className="cpx-label">{label}</span>
      <span className="cpx-value">{children}</span>
    </div>
  );
}

/** Кнопка действия: занята, пока идёт запрос; итог — в общей строке сообщения. */
export function useAction(onDone: () => void) {
  const [busy, setBusy] = useState<string | null>(null);
  const [msg, setMsg] = useState<{ text: string; error: boolean } | null>(null);
  const run = async (key: string, fn: () => Promise<string | void>) => {
    setBusy(key);
    setMsg(null);
    try {
      const text = await fn();
      if (text) setMsg({ text, error: false });
      onDone();
    } catch (e) {
      setMsg({ text: errorText(e), error: true });
    } finally {
      setBusy(null);
    }
  };
  return { busy, msg, run };
}

export function Msg({ msg }: { msg: { text: string; error: boolean } | null }) {
  if (!msg) return null;
  return <div className={`cpx-msg${msg.error ? ' error' : ''}`}>{msg.text}</div>;
}
