// Мини-чат с аватаром: в окне компаньона на рабочем столе и у аватара в самой панели (телефон, ПК —
// кнопка 💬 в `Companion.tsx`). Владелец пишет аватару напрямую. Своя история
// (`/api/companion/chat`), чат куратора не трогается, команд нет — только разговор. Отвечает своя
// модель (выбор в «Вид» → «Компаньон», по умолчанию дешёвая открытая), она видна в шапке.
// Ответ — облачко, голос (если включён), эмоция и движение аватара.

import { useEffect, useRef, useState } from 'react';

import { api, errorText } from '../api.ts';
import { companion } from './bus.ts';
import { chatProject, keyboardLift, lastModel, replyCue, type ChatLine } from './desktop.ts';
import { parseCues, stripCues } from './tags.ts';

/** Сколько последних сообщений видно в окошке. */
const SHOWN = 8;

export function DesktopChat({
  onClose,
  className = '',
  lift = false,
}: {
  onClose: () => void;
  /** Доп. класс (панель: место у аватара по режиму). */
  className?: string;
  /** Чат прижат к низу страницы: поднимать над экранной клавиатурой (`visualViewport`). */
  lift?: boolean;
}) {
  const root = useRef<HTMLDivElement>(null);
  const [items, setItems] = useState<ChatLine[]>([]);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const list = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const model = lastModel(items);

  useEffect(() => {
    void api<{ items: ChatLine[] }>('/api/companion/chat')
      .then((r) => setItems(r.items))
      .catch((e: unknown) => setError(errorText(e)));
    input.current?.focus();
  }, []);

  useEffect(() => {
    const vv = typeof visualViewport === 'undefined' ? null : visualViewport;
    if (!lift || !vv) return;
    const sync = () => {
      const el = root.current;
      const host = el?.parentElement;
      if (!el || !host) return;
      // Низ чата без подъёма — низ контейнера минус отступ из CSS (`bottom: 8px`).
      el.style.setProperty('--kb', `${keyboardLift(host.getBoundingClientRect().bottom - 8, vv)}px`);
    };
    sync();
    vv.addEventListener('resize', sync);
    vv.addEventListener('scroll', sync);
    return () => {
      vv.removeEventListener('resize', sync);
      vv.removeEventListener('scroll', sync);
    };
  }, [lift]);

  useEffect(() => {
    list.current?.scrollTo({ top: list.current.scrollHeight });
  }, [items.length, busy]);

  const send = async () => {
    const t = text.trim();
    if (!t || busy) return;
    setBusy(true);
    setError('');
    setText('');
    setItems((l) => [...l, { role: 'owner', text: t, ts: new Date().toISOString() }]);
    companion.cue({ emotion: 'surprised' });
    try {
      const r = await api<{ reply: ChatLine; items: ChatLine[] }>('/api/companion/chat', { json: { text: t, project: chatProject() } });
      setItems(r.items);
      companion.cue(replyCue(r.reply, parseCues));
    } catch (e) {
      setError(errorText(e));
      companion.cue({ emotion: 'sad' });
    } finally {
      setBusy(false);
      input.current?.focus();
    }
  };

  const forget = async () => {
    try {
      await api('/api/companion/chat', { method: 'DELETE' });
      setItems([]);
      setError('');
    } catch (e) {
      setError(errorText(e));
    }
  };

  return (
    <div
      ref={root}
      className={`desk-chat${className ? ` ${className}` : ''}`}
      data-hit
    >
      <div className="desk-chat-head">
        <span
          className="muted small desk-chat-title"
          title={model ? `Отвечает модель ${model}` : 'Модель мини-чата — в «Вид» → «Компаньон»'}
        >
          Разговор с компаньоном{model ? ` · ${model}` : ''}
        </span>
        <button
          className="icon-btn"
          onClick={() => void forget()}
          title="Забыть разговор (история мини-чата)"
          aria-label="Забыть разговор"
          disabled={busy || items.length === 0}
        >
          🗑
        </button>
        <button
          className="icon-btn"
          onClick={onClose}
          title="Скрыть чат"
          aria-label="Скрыть чат"
        >
          ×
        </button>
      </div>
      <div
        className="desk-chat-list"
        ref={list}
      >
        {items.slice(-SHOWN).map((l, i) => (
          <div
            key={`${l.ts}:${i}`}
            className={`desk-chat-msg ${l.role}`}
          >
            {l.role === 'avatar' ? stripCues(l.text) : l.text}
          </div>
        ))}
        {busy && <div className="desk-chat-msg avatar muted">…</div>}
        {error && <div className="desk-chat-error">{error}</div>}
      </div>
      <textarea
        ref={input}
        className="desk-chat-input"
        rows={1}
        value={text}
        placeholder="Напиши мне…"
        aria-label="Сообщение компаньону"
        maxLength={2000}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            void send();
          }
          if (e.key === 'Escape') onClose();
        }}
      />
    </div>
  );
}
