// Кнопка микрофона в поле ввода куратора (разговор голосом, `talk.ts`). Держать — говорить, отпустить —
// фраза уходит куратору; короткое нажатие — «без рук» (конец фразы по тишине) до следующего нажатия.
// Над кнопкой — что сейчас происходит: слушаю, пишу (с громкостью), компаньон говорит, распознаю.
// Микрофон открыт только пока держат кнопку или включено «без рук».

import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react';

import { Icon } from '../components/Icon.tsx';
import { companion } from './bus.ts';
import { Mic, recognizeOnServer, TAIL_MS, TalkError, TalkSession, webSpeechPhrase, type SttEngine, type TalkHooks, type TalkState } from './talk.ts';
import { ownerInput } from './useInitiative.ts';

/** Нажатие короче — переключить «без рук», а не фраза, мс. */
const TAP_MS = 300;
/** «Без рук» переживает пересоздание поля ввода (смена сессии куратора) в эти мс. */
const KEEP_HANDS_MS = 3000;
let handsLeftAt = 0;

type WebPhrase = ReturnType<typeof webSpeechPhrase>;

const STATUS: Record<TalkState, string> = {
  off: '',
  opening: 'Открываю микрофон…',
  listening: 'Слушаю…',
  recording: 'Говорите…',
  muted: 'Компаньон говорит — не слушаю',
  recognizing: 'Распознаю…',
};

/** `onText` — отправить фразу куратору; `false` — не ушла (текст остаётся в подсказке над кнопкой). */
export function TalkButton({ engine, onText }: { engine: SttEngine; onText: (text: string) => Promise<boolean> }) {
  const [state, setState] = useState<TalkState>('off');
  const [note, setNote] = useState<{ text: string; kind: 'error' | 'info' } | null>(null);
  const [hands, setHands] = useState(false);
  const handsRef = useRef(false);
  const wrap = useRef<HTMLSpanElement>(null);
  const mic = useRef<Mic | null>(null);
  const session = useRef<TalkSession | null>(null);
  const opening = useRef<Promise<TalkSession | null> | null>(null);
  const press = useRef<number | null>(null);
  const web = useRef<WebPhrase | null>(null);
  const dead = useRef(false);
  const live = useRef({ onText, engine });
  live.current = { onText, engine };

  const hooks = useRef<TalkHooks>({
    speaking: () => companion.talking,
    interrupt: () => companion.stopSpeaking(),
    recognize: (wav) => recognizeOnServer(wav),
    onText: (t) => {
      ownerInput.sent();
      void live.current.onText(t).then((ok) => {
        if (!ok && !dead.current) setNote({ text: `Не ушло куратору: «${t}»`, kind: 'error' });
      });
    },
    onState: (s, level) => {
      if (dead.current) return;
      // Новая фраза — прошлое «не расслышала» уже не к месту (ошибки остаются до щелчка).
      if (s === 'recording') setNote((n) => (n?.kind === 'info' ? null : n));
      setState(s);
      wrap.current?.style.setProperty('--talk-level', String(Math.min(1, level * 8)));
    },
    onNote: (text, kind) => {
      if (!dead.current) setNote(text ? { text, kind } : null);
    },
  }).current;

  // Пока пишу или распознаю — инициатива компаньона молчит (как при наборе текста).
  useEffect(() => ownerInput.draft(state === 'recording' || state === 'recognizing'), [state]);

  const closeMic = () => {
    mic.current?.close();
    mic.current = null;
    session.current = null;
  };

  const openMic = (): Promise<TalkSession | null> => {
    if (session.current) return Promise.resolve(session.current);
    opening.current ??= (async () => {
      setState('opening');
      try {
        const m = await Mic.open((s, l, ms) => session.current?.frame(s, l, ms));
        if (dead.current) {
          m.close();
          return null;
        }
        mic.current = m;
        session.current = new TalkSession(hooks, m.rate, m.echoCancel);
        return session.current;
      } catch (e) {
        hooks.onNote(e instanceof Error ? e.message : String(e), 'error');
        setHands(false);
        handsRef.current = false;
        setState('off');
        return null;
      } finally {
        opening.current = null;
      }
    })();
    return opening.current;
  };

  // ---- Web Speech (движок «browser») ----
  const webPhrase = (after: () => void) => {
    if (web.current) return;
    try {
      web.current = webSpeechPhrase(
        (text) => hooks.onText(text),
        (msg) => hooks.onNote(msg, 'error'),
        () => {
          web.current = null;
          if (!dead.current) after();
        },
      );
      setState('recording');
    } catch (e) {
      hooks.onNote(e instanceof TalkError ? e.message : String(e), 'error');
      handsRef.current = false;
      setHands(false);
      setState('off');
    }
  };
  const webLoop = () => {
    if (!handsRef.current || dead.current || web.current) return;
    if (companion.talking) {
      setState('muted');
      return;
    }
    webPhrase(() => {
      setState(handsRef.current ? 'listening' : 'off');
      setTimeout(webLoop, 250);
    });
  };

  const setHandsFree = (on: boolean) => {
    handsRef.current = on;
    setHands(on);
    setNote(null);
    if (live.current.engine === 'browser') {
      if (on) webLoop();
      else {
        web.current?.abort();
        setState('off');
      }
      return;
    }
    if (on) void openMic().then((s) => s?.setHandsFree(true));
    else {
      session.current?.setHandsFree(false);
      closeMic();
      setState('off');
    }
  };

  // Голос компаньона: Web Speech на время реплики останавливается (свой микрофон — в TalkSession).
  useEffect(
    () =>
      companion.subscribe((cmd) => {
        if (cmd.type !== 'talking' || live.current.engine !== 'browser' || !handsRef.current) return;
        if (cmd.talking) {
          web.current?.abort();
          setState('muted');
        } else setTimeout(webLoop, TAIL_MS);
      }),
    [], // eslint-disable-line react-hooks/exhaustive-deps
  );

  useEffect(() => {
    dead.current = false;
    if (Date.now() - handsLeftAt < KEEP_HANDS_MS) setHandsFree(true);
    return () => {
      if (handsRef.current) handsLeftAt = Date.now();
      dead.current = true;
      web.current?.abort();
      closeMic();
    };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  // Сменили движок — начать заново.
  const firstEngine = useRef(engine);
  useEffect(() => {
    if (firstEngine.current === engine) return;
    firstEngine.current = engine;
    web.current?.abort();
    closeMic();
    handsRef.current = false;
    setHands(false);
    setState('off');
  }, [engine]);

  const down = (e: ReactPointerEvent<HTMLButtonElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture?.(e.pointerId);
    press.current = Date.now();
    setNote(null);
    if (live.current.engine === 'browser') {
      if (companion.talking) companion.stopSpeaking();
      if (!handsRef.current) webPhrase(() => setState(handsRef.current ? 'listening' : 'off'));
      return;
    }
    void openMic().then((s) => {
      if (s && press.current !== null) s.holdStart();
      else if (!press.current && !handsRef.current) closeMic();
    });
  };

  const up = () => {
    const at = press.current;
    press.current = null;
    if (at === null) return;
    const tap = Date.now() - at < TAP_MS;
    if (live.current.engine === 'browser') {
      if (tap) {
        if (!handsRef.current) web.current?.abort();
        setHandsFree(!handsRef.current);
      } else if (!handsRef.current) web.current?.stop();
      return;
    }
    const s = session.current;
    if (tap) {
      s?.cancel();
      setHandsFree(!handsRef.current);
      return;
    }
    s?.holdEnd();
    if (!handsRef.current) closeMic();
  };

  const status = note?.text || STATUS[state];
  const title = hands ? 'Без рук: слушаю, конец фразы — по паузе. Нажмите, чтобы выключить; держите — говорить сразу' : 'Держите и говорите — фраза уйдёт куратору. Коротко нажмите — режим «без рук»';
  return (
    <span
      ref={wrap}
      className={`talk talk-${state}${hands ? ' talk-hands' : ''}`}
      data-talk={state}
    >
      {status && (
        <span
          className={`talk-status${note?.kind === 'error' ? ' error' : ''}`}
          role="status"
          aria-live="polite"
          onClick={() => setNote(null)}
        >
          {(state === 'recording' || state === 'listening') && !note && <span className="talk-level" />}
          {status}
        </span>
      )}
      <button
        type="button"
        className={`send-btn attach talk-btn${state !== 'off' ? ' on' : ''}`}
        title={title}
        aria-label={hands ? 'Разговор голосом: без рук (выключить)' : 'Держать и говорить'}
        aria-pressed={hands || state === 'recording'}
        onPointerDown={down}
        onPointerUp={up}
        onPointerCancel={up}
        onContextMenu={(e) => e.preventDefault()}
        onKeyDown={(e) => {
          // С клавиатуры: Enter/пробел — переключить «без рук».
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            setHandsFree(!handsRef.current);
          }
        }}
      >
        <Icon name="mic" />
      </button>
    </span>
  );
}
