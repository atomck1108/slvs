// Аватар компаньона (ленивый чанк вместе с three.js): холст, облачко реплики, сердечко симпатии,
// кнопки режима, мини-чат с аватаром (💬, `DesktopChat.tsx`). Команды приходят через `bus.ts` (теги ответа куратора, реакции доски).

import { useEffect, useRef, useState, type ReactNode } from 'react';

import { api } from '../api.ts';
import { gate, heartFill, type Levels } from './affection.ts';
import { companion } from './bus.ts';
import { DesktopChat } from './DesktopChat.tsx';
import { PANEL_CHAT_KEY, readChatOpen, saveChatOpen } from './desktop.ts';
import type { ModelSource } from './outfits.ts';
import { turnAngle } from './facing.ts';
import { CompanionStage, type Framing } from './stage.ts';
import { sayMs, sayTime, type SayEntry } from './tags.ts';
import { TouchReactor } from './touch.ts';
import { bindTouch } from './touchInput.ts';
import { TouchLive, type SavedLine, type TouchLine } from './touchLive.ts';
import { TOUCH_WARM } from './touchLines.ts';
import { useVoicePrefs } from './useVoicePrefs.ts';
import { claimSay, HIDDEN_DELAY, mouthMode, SayQueue, VoicePlayer, type VoiceConfig } from './voice.ts';

export type CompanionMode = 'corner' | 'full' | 'mini';

/** Начало `sayId` фраз касаний (голос: новое касание перебивает прошлую фразу касания). */
const TOUCH_SAY = 'touch:';

export interface CompanionLove {
  level: number;
  max: number;
  tierLabel: string;
}

/** Журнал реплик аватара: компактная панель, новые внизу. */
function SayLog({ log, mode, onClose }: { log: readonly SayEntry[]; mode: CompanionMode; onClose: () => void }) {
  const list = useRef<HTMLOListElement>(null);
  useEffect(() => {
    const el = list.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [log.length]);
  return (
    <div
      className={`companion-log companion-log-${mode}`}
      role="dialog"
      aria-label="Реплики аватара"
    >
      <div className="companion-log-head">
        <span>Реплики аватара</span>
        <button
          className="icon-btn"
          onClick={onClose}
          title="Закрыть"
          aria-label="Закрыть реплики аватара"
        >
          ×
        </button>
      </div>
      {log.length === 0 ? (
        <div className="companion-log-empty">Реплик пока нет</div>
      ) : (
        <ol
          className="companion-log-list"
          ref={list}
        >
          {log.map((e) => (
            <li key={e.id}>
              <time dateTime={e.ts}>{sayTime(e.ts)}</time>
              <span>{e.text}</span>
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}

/** Сердечко: заливка снизу по уровню, число и всплывающее «+N» при изменении. */
function Heart({ love, mini }: { love: CompanionLove; mini: boolean }) {
  const prev = useRef(love.level);
  const [delta, setDelta] = useState<{ n: number; at: number } | null>(null);
  useEffect(() => {
    const d = love.level - prev.current;
    prev.current = love.level;
    if (!d) return;
    const at = Date.now();
    setDelta({ n: d, at });
    const t = setTimeout(() => setDelta((x) => (x?.at === at ? null : x)), 2600);
    return () => clearTimeout(t);
  }, [love.level]);
  const fill = heartFill(love.level, love.max);
  const top = 2 + 20 * (1 - fill);
  const id = mini ? 'companion-heart-mini' : 'companion-heart';
  return (
    <div
      className={`companion-heart${mini ? ' mini' : ''}`}
      title={`Симпатия ${love.level}/${love.max} · ${love.tierLabel}`}
      aria-label={`Симпатия ${love.level} из ${love.max}, ${love.tierLabel}`}
      data-level={love.level}
    >
      <svg viewBox="0 0 24 22" aria-hidden="true">
        <defs>
          <clipPath id={id}>
            <path d="M12 21 C5 15.5 1 12 1 7.2 1 3.8 3.6 1.3 6.8 1.3 9 1.3 10.9 2.5 12 4.3 13.1 2.5 15 1.3 17.2 1.3 20.4 1.3 23 3.8 23 7.2 23 12 19 15.5 12 21 Z" />
          </clipPath>
        </defs>
        <rect className="companion-heart-empty" x="0" y="0" width="24" height="22" clipPath={`url(#${id})`} />
        <rect className="companion-heart-fill" x="0" y={top} width="24" height={22 - top} clipPath={`url(#${id})`} />
        <path className="companion-heart-line" d="M12 21 C5 15.5 1 12 1 7.2 1 3.8 3.6 1.3 6.8 1.3 9 1.3 10.9 2.5 12 4.3 13.1 2.5 15 1.3 17.2 1.3 20.4 1.3 23 3.8 23 7.2 23 12 19 15.5 12 21 Z" />
      </svg>
      {!mini && <span className="companion-heart-num">{love.level}</span>}
      {delta && !mini && (
        <span
          key={delta.at}
          className={`companion-heart-delta ${delta.n > 0 ? 'up' : 'down'}`}
        >
          {delta.n > 0 ? `+${delta.n}` : delta.n}
        </span>
      )}
    </div>
  );
}

export default function Companion({
  mode,
  model,
  background,
  uploadedMotions,
  love,
  levels,
  log,
  voice,
  onMode,
  onStage,
  extraCtrl,
  chat = false,
  touchLive,
}: {
  mode: CompanionMode;
  /** Модель действующего наряда; меняется `key` — перезагрузка модели (сцена та же). */
  model: ModelSource;
  /** Фон полноэкранного режима. */
  background: { className: string; image?: string };
  uploadedMotions: string[];
  love: CompanionLove;
  /** С какого уровня симпатии открыто движение. */
  levels: Levels;
  /** Журнал реплик аватара (из ответов куратора). */
  log: readonly SayEntry[];
  /** Движок, голос и скорость (сервер); вкл/выкл и громкость — на устройстве (`useVoicePrefs`). */
  voice: VoiceConfig;
  onMode: (m: CompanionMode) => void;
  /** Сцена создана (`null` — убрана): окно на рабочем столе берёт у неё рамку модели. */
  onStage?: (s: CompanionStage | null) => void;
  /** Кнопки перед журналом реплик (панель: «Вынести на рабочий стол»). */
  extraCtrl?: ReactNode;
  /** Мини-чат с аватаром (панель; окно на рабочем столе держит свой). */
  chat?: boolean;
  /** Живые фразы на касания (`touchLive.ts`): `on` — живые реплики включены, `project` — стиль голоса. */
  touchLive?: { on: boolean; project?: string };
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const stage = useRef<CompanionStage | null>(null);
  const live = useRef({ motions: uploadedMotions, level: love.level, levels, mode });
  live.current = { motions: uploadedMotions, level: love.level, levels, mode };
  const liveTouch = useRef<TouchLive | null>(null);
  const touchProject = useRef('');
  touchProject.current = touchLive?.project ?? '';
  if (!liveTouch.current) {
    liveTouch.current = new TouchLive((a) => api<TouchLine>('/api/companion/touch/line', { json: { ...a, project: touchProject.current } }));
  }
  liveTouch.current.enabled = !!touchLive?.on;
  // Сохранённые живые фразы касаний — звучат вместо заготовок (без повторов подряд).
  const touchProjectId = touchLive?.project ?? '';
  useEffect(() => {
    let gone = false;
    api<{ lines: SavedLine[] }>(`/api/companion/touch/lines?project=${encodeURIComponent(touchProjectId)}`)
      .then((r) => {
        if (!gone && Array.isArray(r?.lines)) liveTouch.current?.load(r.lines);
      })
      .catch(() => undefined);
    return () => {
      gone = true;
    };
  }, [touchProjectId]);
  const [state, setState] = useState<'loading' | 'ready' | 'error'>('loading');
  const [error, setError] = useState('');
  const [say, setSay] = useState<string | null>(null);
  const [logOpen, setLogOpenState] = useState(false);
  const [chatOpen, setChatOpenState] = useState(() => chat && readChatOpen(undefined, PANEL_CHAT_KEY, false));
  // Журнал и чат — по одному: оба ложатся в одно место.
  const setLogOpen = (open: boolean) => {
    setLogOpenState(open);
    if (open && chatOpen) setChatOpen(false);
  };
  const setChatOpen = (open: boolean) => {
    setChatOpenState(open);
    saveChatOpen(open, undefined, PANEL_CHAT_KEY);
    if (open) setLogOpenState(false);
  };
  const sayTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const framing: Framing = mode === 'mini' ? 'face' : mode;
  const [prefs] = useVoicePrefs();
  const liveVoice = useRef({ prefs, voice });
  liveVoice.current = { prefs, voice };
  /** Ошибка голоса (движок, звук заблокирован): компаньон продолжает без звука. */
  const [voiceNote, setVoiceNote] = useState('');
  const noteTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [talking, setTalking] = useState(false);
  const queue = useRef<SayQueue | null>(null);
  const onStageRef = useRef(onStage);
  onStageRef.current = onStage;

  useEffect(() => {
    if (!canvas.current) return;
    const s = new CompanionStage(canvas.current, framing, (name) => `/api/companion/motions/${encodeURIComponent(name)}`);
    stage.current = s;
    onStageRef.current?.(s);
    s.setBusy(companion.busy);
    const showSay = (text: string | null, ms: number) => {
      setSay(text);
      clearTimeout(sayTimer.current);
      if (text) sayTimer.current = setTimeout(() => setSay(null), ms);
    };
    // Без звука: облачко на время по длине фразы, рот по буквам.
    const silent = (text: string, face = true) => {
      showSay(text, sayMs(text));
      s.speak({ text }, face);
    };
    // Голос: AudioContext и запросы к движку — только когда владелец включил голос на устройстве.
    const player = new VoicePlayer();
    const q = new SayQueue(async (item, signal) => {
      const { prefs: p, voice: cfg } = liveVoice.current;
      // Ответ на касание — не поворачиваясь (хозяин может гладить спинку).
      const face = !item.id.startsWith(TOUCH_SAY);
      if (!p.enabled) {
        silent(item.text, face);
        return;
      }
      setTalking(true);
      companion.setTalking(true);
      showSay(item.text, 60_000);
      let started = false;
      try {
        await player.say(item.text, cfg, p.volume, signal, (pb) => {
          started = true;
          const m = mouthMode({ audio: true, analyser: !!pb.level, text: true });
          if (m === 'volume' && pb.level) s.speak({ level: pb.level }, face);
          else s.speak({ text: item.text }, face);
        });
        if (started) s.stopSpeaking();
        showSay(signal.aborted ? null : item.text, 1200);
      } catch (e) {
        if (signal.aborted) {
          showSay(null, 0);
          return;
        }
        setVoiceNote(e instanceof Error ? e.message : String(e));
        clearTimeout(noteTimer.current);
        noteTimer.current = setTimeout(() => setVoiceNote(''), 8000);
        // Движок не смог — реплика без звука, следующая подождёт, пока эта «договорит».
        silent(item.text, face);
        await new Promise<void>((r) => {
          const t = setTimeout(r, Math.min(sayMs(item.text), 6000));
          signal.addEventListener('abort', () => {
            clearTimeout(t);
            s.stopSpeaking();
            r();
          });
        });
      } finally {
        setTalking(false);
        companion.setTalking(false);
      }
    });
    queue.current = q;
    /** Реплика `[say]` куратора: звучит в одной вкладке — видимой, а фоновая — если её никто не взял. */
    const voiced = (id: string, text: string) => {
      const take = () => {
        if (claimSay(id, globalThis.localStorage ?? null)) q.push({ id, text });
        else silent(text);
      };
      if (document.hidden) setTimeout(take, HIDDEN_DELAY);
      else take();
    };
    const off = companion.subscribe((cmd) => {
      switch (cmd.type) {
        case 'cue': {
          const { level, levels: lv, motions } = live.current;
          const cue = gate(cmd.cue, level, lv);
          // Ответ куратора или мини-чата, реплика — повернуться лицом к хозяину. Реакция на касание —
          // нет (хозяин может гладить спинку); движение (поза) — при нынешнем угле.
          const fromTouch = !!cmd.cue.sayId?.startsWith(TOUCH_SAY);
          // Поворот по тегу `[turn:…]`: этот ответ к хозяину не разворачивает, поза — при этом угле.
          const turn = cmd.cue.turn ? turnAngle(cmd.cue.turn) : null;
          if (turn !== null) s.turnTo(turn);
          // Новый ответ (куратора — `attend`, мини-чата — `chat:`) отменяет прежнюю команду, реплика из
          // того же ответа — нет.
          else if (!fromTouch && (cmd.cue.attend || cue.say)) s.attend(!!cmd.cue.attend || !!cmd.cue.sayId?.startsWith('chat:'));
          if (cue.emotion) s.emote(cue.emotion);
          if (cue.motion) void s.play(cue.motion, motions);
          if (cue.say) {
            // Новое касание перебивает прошлую реплику касания (реплики куратора — нет).
            if (cmd.cue.sayId?.startsWith(TOUCH_SAY) && q.speaking?.id.startsWith(TOUCH_SAY)) q.stop();
            // Голос — реплики `[say]` из ответа куратора и фразы касаний, только если он включён здесь.
            if (liveVoice.current.prefs.enabled && cmd.cue.sayId && cue.say === cmd.cue.say) voiced(cmd.cue.sayId, cue.say);
            else if (!q.speaking) silent(cue.say, !fromTouch);
          }
          break;
        }
        case 'busy':
          s.setBusy(cmd.busy);
          break;
        case 'speak':
          s.speak(cmd.input);
          break;
        case 'stop-speaking':
          q.stop();
          s.stopSpeaking();
          break;
      }
    });
    // Касания: клик и поглаживание по зонам модели → реакция, приятные растят симпатию (лимит — сервер).
    const reactor = new TouchReactor();
    let touchN = 0;
    const el = canvas.current;
    const offTouch = bindTouch({
      canvas: el,
      pick: (x, y) => s.pick(x, y),
      active: () => live.current.mode !== 'mini',
      onStroking: (zone) => s.setStroking(zone),
      onTouch: (zone, gesture) => {
        s.touched();
        const { level, levels: lv } = live.current;
        const r = reactor.react(zone, gesture, level, lv, Date.now());
        touchN += 1;
        // Последнее касание на холсте — видно на стенде (как `data-mouth`).
        el.dataset.touch = `${zone}.${gesture}:${r.kind}:${touchN}`;
        const sayId = `${TOUCH_SAY}${Date.now()}:${touchN}`;
        // Живая фраза: эмоция и движение — сразу, фраза — от модели или локальная, если та не успела.
        const lt = liveTouch.current;
        const warm = level >= TOUCH_WARM;
        // Вместо локальной заготовки — случайная из сохранённых живых фраз этого места или она сама.
        const fallback = () => (lt && r.reaction.say ? lt.pick(r.key, warm, r.reaction.say) : r.reaction.say);
        const asked = lt?.ask({ zone, gesture, kind: r.kind, emotion: r.reaction.emotion }, Date.now());
        if (!asked) {
          companion.cue({ ...r.reaction, say: fallback(), sayId });
        } else {
          // `sayId` касания — и окно на рабочем столе эту реакцию не повторит (`desktop.ts`).
          companion.cue({ ...r.reaction, say: undefined, sayId });
          void asked.then((res) => {
            if (res === 'stale') return;
            el.dataset.touchLine = res === 'local' ? 'local' : `${res.line.from ?? 'live'}:${res.line.model ?? ''}`;
            if (res === 'local') {
              companion.cue({ say: fallback(), sayId });
            } else {
              lt?.remember(r.key, warm, res.line.text);
              lt?.said(r.key, warm, res.line.text);
              companion.cue({ say: res.line.text, emotion: res.line.emotion ?? undefined, sayId });
            }
          });
        }
        if (r.kind !== 'enough') void api('/api/companion/touch', { method: 'POST', json: { zone, gesture } }).catch(() => undefined);
      },
    });
    const ro = new ResizeObserver(() => s.resize());
    ro.observe(canvas.current);
    return () => {
      off();
      offTouch();
      ro.disconnect();
      clearTimeout(sayTimer.current);
      clearTimeout(noteTimer.current);
      q.stop();
      companion.setTalking(false);
      player.dispose();
      queue.current = null;
      onStageRef.current?.(null);
      s.dispose();
      stage.current = null;
    };
    // Режим меняет только кадр (эффект ниже), наряд — модель (ещё ниже), а не сцену.
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const s = stage.current;
    if (!s) return;
    let stale = false;
    setState('loading');
    setError('');
    // Встроенной модели нет: наряд не открылся — показываем ошибку.
    s.load(model.url)
      .then(() => {
        if (!stale) setState('ready');
      })
      .catch((e: unknown) => {
        if (stale) return;
        setError(`Модель не открылась: ${e instanceof Error ? e.message : String(e)}`);
        setState('error');
      });
    return () => {
      stale = true;
    };
  }, [model.key]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    stage.current?.frame(framing);
    stage.current?.resize();
  }, [framing]);

  const bg = mode === 'full' ? ` ${background.className}` : '';
  const logBtn = (
    <button
      className={`icon-btn companion-log-btn${logOpen ? ' on' : ''}`}
      onClick={() => setLogOpen(!logOpen)}
      title="Реплики аватара"
      aria-label="Реплики аватара"
      aria-expanded={logOpen}
    >
      📜
    </button>
  );
  const chatBtn = chat ? (
    <button
      className={`icon-btn companion-log-btn${chatOpen ? ' on' : ''}`}
      onClick={() => setChatOpen(!chatOpen)}
      title="Написать компаньону (свой разговор, без чата куратора)"
      aria-label="Чат с компаньоном"
      aria-pressed={chatOpen}
    >
      💬
    </button>
  ) : null;
  return (
    <>
      <div
        className={`companion companion-${mode} companion-${state}${bg}`}
        style={mode === 'full' && background.image ? { backgroundImage: `url("${background.image}")` } : undefined}
      >
        <canvas
          ref={canvas}
          className="companion-canvas"
          onClick={mode === 'mini' ? () => onMode('full') : undefined}
          aria-label="Компаньон куратора"
          title={mode === 'mini' ? 'Компаньон: развернуть' : undefined}
        />
        <Heart
          love={love}
          mini={mode === 'mini'}
        />
        {state === 'loading' && <div className="companion-note">Загружаю…</div>}
        {error && <div className="companion-note warn">{error}</div>}
        {voiceNote && !error && (
          <div
            className="companion-note warn companion-voice-note"
            role="status"
          >
            {voiceNote}
          </div>
        )}
        {say && mode !== 'mini' && <div className="companion-say">{say}</div>}
        {mode !== 'mini' && (
          <div className="companion-ctrl">
            {talking && (
              <button
                className="icon-btn"
                onClick={() => queue.current?.stop()}
                title="Замолчать"
                aria-label="Компаньон: замолчать"
              >
                🔇
              </button>
            )}
            {extraCtrl}
            {chatBtn}
            {logBtn}
            <button
              className="icon-btn"
              onClick={() => onMode(mode === 'full' ? 'corner' : 'full')}
              title={mode === 'full' ? 'В угол' : 'На весь чат'}
              aria-label={mode === 'full' ? 'Компаньон в угол' : 'Компаньон на весь чат'}
            >
              {mode === 'full' ? '⤡' : '⤢'}
            </button>
            <button
              className="icon-btn"
              onClick={() => onMode('mini')}
              title="Свернуть"
              aria-label="Свернуть компаньона"
            >
              –
            </button>
          </div>
        )}
      </div>
      {mode === 'mini' && say && <div className="companion-say companion-say-mini">{say}</div>}
      {mode === 'mini' && (
        <div className="companion-logbtn-mini">
          {chatBtn}
          {logBtn}
        </div>
      )}
      {logOpen && (
        <SayLog
          log={log}
          mode={mode}
          onClose={() => setLogOpen(false)}
        />
      )}
      {chat && chatOpen && (
        <DesktopChat
          className={`companion-chat companion-chat-${mode}`}
          lift
          onClose={() => setChatOpen(false)}
        />
      )}
    </>
  );
}
