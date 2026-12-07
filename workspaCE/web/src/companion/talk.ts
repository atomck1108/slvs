// Разговор голосом с компаньоном: микрофон → фраза → текст → обычное сообщение куратору.
// Звук пишет сама страница (Web Audio → 16 кГц моно → WAV, без MediaRecorder: в WebKitGTK его кодеков
// может не быть) и шлёт на сервер (`/api/companion/stt/recognize`, whisper.cpp или облако); движок
// «browser» — Web Speech самой страницы. Запись живёт только в памяти, на диск сервера она ложится
// на время распознавания. Включает разговор владелец на устройстве (по умолчанию выключен).
// Пока компаньон говорит, «без рук» не слушает (иначе услышит сам себя); перебить — кнопкой или
// голосом погромче, если браузер подавляет эхо. Без React и three.js. Тест: companionTalk.test.ts.

// ---------- Настройки устройства ----------

export type SttEngine = 'whisper' | 'openai' | 'browser';

export const STT_ENGINE_LABELS: Record<SttEngine, string> = {
  whisper: 'whisper.cpp (локально, на сервере панели)',
  openai: 'Облако (OpenAI-совместимый /v1/audio/transcriptions)',
  browser: 'Браузер (Web Speech; в окне Linux его нет)',
};

/** Вкл/выкл — на этом устройстве (localStorage). */
export interface TalkPrefs {
  enabled: boolean;
}

export const TALK_PREFS_KEY = 'desk.companion.talk';
export const TALK_PREFS_EVENT = 'desk-talk-prefs';
export const DEFAULT_TALK_PREFS: TalkPrefs = { enabled: false };

/** Настройки из сохранённого значения: по умолчанию разговор голосом выключен. */
export function readTalkPrefs(raw: unknown): TalkPrefs {
  const o = (raw && typeof raw === 'object' ? raw : {}) as Partial<TalkPrefs>;
  return { enabled: o.enabled === true };
}

export function loadTalkPrefs(storage: Pick<Storage, 'getItem'> | null = globalThis.localStorage ?? null): TalkPrefs {
  try {
    const raw = storage?.getItem(TALK_PREFS_KEY);
    return readTalkPrefs(raw ? JSON.parse(raw) : null);
  } catch {
    return { ...DEFAULT_TALK_PREFS };
  }
}

export function saveTalkPrefs(p: TalkPrefs) {
  try {
    localStorage.setItem(TALK_PREFS_KEY, JSON.stringify(readTalkPrefs(p)));
  } catch {
    // приватный режим — живём без сохранения
  }
  window.dispatchEvent(new Event(TALK_PREFS_EVENT));
}

// ---------- Звук ----------

/** Частота, которую ждёт whisper. */
export const STT_RATE = 16000;

/** Понижение частоты усреднением окна (заодно срезает высокие, чтобы не было наложения). */
export function downsample(input: Float32Array, from: number, to = STT_RATE): Float32Array {
  if (from === to) return input.slice();
  if (from < to) throw new Error(`Частота микрофона ${from} Гц ниже ${to}`);
  const ratio = from / to;
  const out = new Float32Array(Math.floor(input.length / ratio));
  for (let i = 0; i < out.length; i++) {
    const a = Math.floor(i * ratio);
    const b = Math.min(input.length, Math.floor((i + 1) * ratio));
    let sum = 0;
    for (let j = a; j < b; j++) sum += input[j];
    out[i] = b > a ? sum / (b - a) : 0;
  }
  return out;
}

/** Отсчёты −1…1 → WAV PCM 16 бит моно. */
export function encodeWav(samples: Float32Array, rate = STT_RATE): ArrayBuffer {
  const buf = new ArrayBuffer(44 + samples.length * 2);
  const v = new DataView(buf);
  const str = (at: number, s: string) => {
    for (let i = 0; i < s.length; i++) v.setUint8(at + i, s.charCodeAt(i));
  };
  str(0, 'RIFF');
  v.setUint32(4, 36 + samples.length * 2, true);
  str(8, 'WAVE');
  str(12, 'fmt ');
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 1, true);
  v.setUint32(24, rate, true);
  v.setUint32(28, rate * 2, true);
  v.setUint16(32, 2, true);
  v.setUint16(34, 16, true);
  str(36, 'data');
  v.setUint32(40, samples.length * 2, true);
  for (let i = 0; i < samples.length; i++) {
    const s = Math.max(-1, Math.min(1, samples[i]));
    v.setInt16(44 + i * 2, s < 0 ? s * 0x8000 : s * 0x7fff, true);
  }
  return buf;
}

export function rms(buf: Float32Array): number {
  if (!buf.length) return 0;
  let sum = 0;
  for (let i = 0; i < buf.length; i++) sum += buf[i] * buf[i];
  return Math.sqrt(sum / buf.length);
}

function concat(chunks: Float32Array[]): Float32Array {
  const out = new Float32Array(chunks.reduce((n, c) => n + c.length, 0));
  let at = 0;
  for (const c of chunks) {
    out.set(c, at);
    at += c.length;
  }
  return out;
}

// ---------- Конец фразы по тишине ----------

export interface VadOptions {
  /** Столько речи подряд — фраза началась, мс. */
  minSpeechMs: number;
  /** Столько тишины — фраза кончилась, мс. */
  silenceMs: number;
  /** Самая длинная фраза, мс (сервер принимает до 60 с). */
  maxMs: number;
  /** Порог речи не ниже этого RMS (тихая комната). */
  minLevel: number;
  /** Речь — во столько раз громче фонового шума. */
  ratio: number;
  /** Столько мс после открытия микрофона — только мерить шум. */
  calibrateMs: number;
}

export const VAD_DEFAULTS: VadOptions = { minSpeechMs: 200, silenceMs: 900, maxMs: 30_000, minLevel: 0.012, ratio: 3, calibrateMs: 400 };

export type VadEvent = 'start' | 'end' | null;

/**
 * Определитель речи по громкости кадров: шум комнаты — скользящее среднее тихих кадров, речь — громче
 * шума в `ratio` раз и не тише `minLevel`. `start` — речь шла `minSpeechMs`, `end` — `silenceMs`
 * тишины после речи или фраза дольше `maxMs`.
 */
export class Vad {
  private o: VadOptions;
  noise = 0.004;
  speaking = false;
  private voiced = 0;
  private quiet = 0;
  private total = 0;
  private heard = 0;

  constructor(o: Partial<VadOptions> = {}) {
    this.o = { ...VAD_DEFAULTS, ...o };
  }

  get threshold(): number {
    return Math.max(this.o.minLevel, this.noise * this.o.ratio);
  }

  /** Кадр громкостью `level` длиной `ms`. */
  feed(level: number, ms: number): VadEvent {
    // Первые мс после открытия микрофона — только слушать комнату (шумная не сойдёт за речь).
    if (this.heard < this.o.calibrateMs) {
      this.heard += ms;
      this.noise += (level - this.noise) * Math.min(1, ms / 100);
      return null;
    }
    const thr = this.threshold;
    if (!this.speaking) {
      // Шум, ставший громче (вентилятор), поднимает порог медленно, ≈за 3 с.
      if (level > this.noise) this.noise += (level - this.noise) * Math.min(1, ms / 3000);
      if (level > thr) {
        this.voiced += ms;
        if (this.voiced >= this.o.minSpeechMs) {
          this.speaking = true;
          this.quiet = 0;
          this.total = this.voiced;
          return 'start';
        }
      } else {
        this.voiced = 0;
        // На тишине шум комнаты подстраивается быстрее (≈1 с).
        this.noise += (level - this.noise) * Math.min(1, ms / 1000);
      }
      return null;
    }
    this.total += ms;
    this.quiet = level > thr * 0.7 ? 0 : this.quiet + ms;
    if (this.quiet >= this.o.silenceMs || this.total >= this.o.maxMs) {
      this.reset();
      return 'end';
    }
    return null;
  }

  /** Речь уже идёт (перебили голосом): ждать только конца фразы. */
  begin() {
    this.speaking = true;
    this.voiced = this.o.minSpeechMs;
    this.quiet = 0;
    this.total = this.voiced;
  }

  reset() {
    this.speaking = false;
    this.voiced = 0;
    this.quiet = 0;
    this.total = 0;
  }
}

// ---------- Ошибки ----------

export class TalkError extends Error {}

/** Почему нет микрофона — понятным языком (и что сделать). */
export function micErrorText(e: unknown, o: { secure: boolean; hasMediaDevices: boolean }): string {
  if (!o.hasMediaDevices) {
    return o.secure
      ? 'В этой оболочке нет доступа к микрофону (getUserMedia). Обновите S.L.V.S. или откройте панель в браузере.'
      : 'Микрофон доступен только по https или на localhost: откройте панель по защищённому адресу (на телефоне — через tailscale serve или https-прокси).';
  }
  const name = e && typeof e === 'object' && 'name' in e ? String((e as { name: unknown }).name) : '';
  switch (name) {
    case 'NotAllowedError':
    case 'SecurityError':
    case 'PermissionDeniedError':
      return 'Доступ к микрофону запрещён: разрешите его для панели (значок в адресной строке или настройки системы → конфиденциальность → микрофон).';
    case 'NotFoundError':
    case 'DevicesNotFoundError':
    case 'OverconstrainedError':
      return 'Микрофон не найден: подключите его или выберите в настройках звука системы.';
    case 'NotReadableError':
    case 'TrackStartError':
    case 'AbortError':
      return 'Микрофон занят другой программой или недоступен системе.';
    default:
      return `Микрофон не открылся: ${e instanceof Error ? e.message : String(e)}`;
  }
}

// ---------- Микрофон ----------

/** Кадр микрофона: отсчёты на родной частоте и громкость. */
export type FrameHandler = (samples: Float32Array, level: number, ms: number) => void;

/**
 * Открытый микрофон: getUserMedia с подавлением эха и шума → ScriptProcessor (есть и в WebKitGTK,
 * и в Safari; AudioWorklet в окне Linux бывает без модулей). Закрытие отпускает устройство — значок
 * записи в системе гаснет.
 */
export class Mic {
  private constructor(
    private stream: MediaStream,
    private ctx: AudioContext,
    private nodes: AudioNode[],
    readonly rate: number,
    /** Браузер подавляет эхо: можно перебивать компаньона голосом. */
    readonly echoCancel: boolean,
  ) {}

  static async open(onFrame: FrameHandler): Promise<Mic> {
    const md = typeof navigator !== 'undefined' ? navigator.mediaDevices : undefined;
    const env = { secure: globalThis.isSecureContext !== false, hasMediaDevices: !!md?.getUserMedia };
    if (!md?.getUserMedia) throw new TalkError(micErrorText(null, env));
    let stream: MediaStream;
    try {
      stream = await md.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1 } });
    } catch (e) {
      throw new TalkError(micErrorText(e, env));
    }
    const AC = globalThis.AudioContext ?? (globalThis as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AC) {
      for (const t of stream.getTracks()) t.stop();
      throw new TalkError('В этой оболочке нет Web Audio: запись голоса недоступна');
    }
    const ctx = new AC();
    if (ctx.state !== 'running') await ctx.resume().catch(() => undefined);
    const src = ctx.createMediaStreamSource(stream);
    const proc = ctx.createScriptProcessor(2048, 1, 1);
    const ms = (2048 / ctx.sampleRate) * 1000;
    proc.onaudioprocess = (e) => {
      const ch = e.inputBuffer.getChannelData(0);
      const copy = new Float32Array(ch);
      onFrame(copy, rms(copy), ms);
    };
    // Обработчик идёт, только когда узел подключён к выходу; через нулевую громкость — без звука.
    const mute = ctx.createGain();
    mute.gain.value = 0;
    src.connect(proc);
    proc.connect(mute);
    mute.connect(ctx.destination);
    const settings = stream.getAudioTracks()[0]?.getSettings?.() ?? {};
    return new Mic(stream, ctx, [src, proc, mute], ctx.sampleRate, settings.echoCancellation === true);
  }

  close() {
    for (const n of this.nodes) n.disconnect();
    for (const t of this.stream.getTracks()) t.stop();
    void this.ctx.close().catch(() => undefined);
  }
}

// ---------- Распознавание ----------

/** WAV → текст движком сервера (пустой — ничего не расслышано). */
export async function recognizeOnServer(wav: ArrayBuffer, signal?: AbortSignal): Promise<string> {
  let res: Response;
  try {
    res = await fetch('/api/companion/stt/recognize', { method: 'POST', headers: { 'content-type': 'audio/wav' }, body: wav, signal });
  } catch (e) {
    if (signal?.aborted) throw e;
    throw new TalkError('Распознавание: сервер панели недоступен');
  }
  let j: { text?: string; error?: string } = {};
  try {
    j = (await res.json()) as typeof j;
  } catch {
    // не JSON
  }
  if (!res.ok) throw new TalkError(j.error ?? `Распознавание: HTTP ${res.status}`);
  return (j.text ?? '').trim();
}

// ---------- Сеанс разговора ----------

export type TalkState =
  /** Микрофон закрыт. */
  | 'off'
  /** Открываю микрофон. */
  | 'opening'
  /** «Без рук»: слушаю, жду речь. */
  | 'listening'
  /** Пишу фразу (держат кнопку или «без рук» услышал речь). */
  | 'recording'
  /** Компаньон говорит — микрофон себя не слушает. */
  | 'muted'
  /** Распознаю фразу. */
  | 'recognizing';

export interface TalkHooks {
  /** Компаньон сейчас говорит. */
  speaking: () => boolean;
  /** Перебить компаньона. */
  interrupt: () => void;
  /** Распознать WAV (сервер) — подменяется в тестах. */
  recognize: (wav: ArrayBuffer) => Promise<string>;
  /** Распознанная фраза — куратору. */
  onText: (text: string) => void;
  onState: (s: TalkState, level: number) => void;
  /** Ошибка или «не расслышала» (`''` — убрать). */
  onNote: (text: string, kind: 'error' | 'info') => void;
}

/** Короче — случайный щелчок, а не фраза, с. */
export const MIN_PHRASE_S = 0.35;
/** После своей реплики ещё столько мс не слушать (хвост эха в комнате). */
export const TAIL_MS = 400;
/**
 * Перебить голосом: громче порога речи во столько раз, набрать столько мс громкого. Паузы между
 * слогами не обнуляют счёт, а убавляют втрое медленнее: живая речь прерывиста.
 */
export const BARGE_RATIO = 4;
export const BARGE_MS = 350;
/** Перед началом речи — столько мс записи (чтобы первый слог не потерялся). */
const PREROLL_MS = 350;

/**
 * Логика разговора без устройства: кадры микрофона → фразы. «Держать и говорить» — `holdStart/holdEnd`,
 * «без рук» — `handsFree(true)`: фразу режет `Vad`. Пока компаньон говорит, кадры не пишутся
 * (`muted`); перебить можно кнопкой (`holdStart`) или голосом — если эхо подавляется.
 */
export class TalkSession {
  state: TalkState = 'off';
  private hands = false;
  private holding = false;
  private chunks: Float32Array[] = [];
  private preroll: Float32Array[] = [];
  private prerollMs = 0;
  private vad: Vad;
  private mutedUntil = 0;
  private barge = 0;
  private level = 0;
  private pending = 0;

  constructor(
    private hooks: TalkHooks,
    private rate: number,
    private echoCancel: boolean,
    vad: Partial<VadOptions> = {},
    private now: () => number = () => Date.now(),
  ) {
    this.vad = new Vad(vad);
  }

  get handsFree(): boolean {
    return this.hands;
  }

  setHandsFree(on: boolean) {
    this.hands = on;
    this.vad.reset();
    if (!on && !this.holding && this.state === 'recording') this.discard();
    this.emit(this.idleState());
  }

  /** Кнопку нажали: перебить компаньона и писать. */
  holdStart() {
    // Запись до нажатия — не голос компаньона: его реплика в фразу не попадает.
    const wasSpeaking = this.hooks.speaking() || this.state === 'muted';
    if (this.hooks.speaking()) this.hooks.interrupt();
    this.mutedUntil = 0;
    this.holding = true;
    this.vad.reset();
    this.chunks = wasSpeaking ? [] : [...this.preroll];
    this.emit('recording');
  }

  /** Кнопку отпустили: фраза — на распознавание. */
  holdEnd() {
    if (!this.holding) return;
    this.holding = false;
    this.finish();
  }

  /** Отменить запись без распознавания. */
  cancel() {
    this.holding = false;
    this.discard();
    this.emit(this.idleState());
  }

  frame(samples: Float32Array, level: number, ms: number) {
    this.level = level;
    if (this.holding) {
      this.chunks.push(samples);
      this.emit('recording');
      return;
    }
    if (!this.hands) return;
    if (this.hooks.speaking()) {
      this.mutedUntil = this.now() + TAIL_MS;
      if (this.state === 'recording') this.discard();
      // Перебить голосом — только если эхо подавляется: иначе свой же голос из колонок громкий.
      if (this.echoCancel && level > this.vad.threshold * BARGE_RATIO) {
        this.barge += ms;
        if (this.barge >= BARGE_MS) {
          this.barge = 0;
          this.hooks.interrupt();
          this.mutedUntil = 0;
          this.vad.reset();
          this.chunks = [...this.preroll, samples];
          this.vad.begin();
          this.emit('recording');
          return;
        }
      } else this.barge = Math.max(0, this.barge - ms / 3);
      this.keep(samples, ms);
      this.emit('muted');
      return;
    }
    this.barge = 0;
    if (this.now() < this.mutedUntil) {
      this.keep(samples, ms);
      this.emit('muted');
      return;
    }
    const ev = this.vad.feed(level, ms);
    if (this.vad.speaking || ev === 'end') this.chunks.push(samples);
    else this.keep(samples, ms);
    if (ev === 'start') this.chunks = [...this.preroll, ...this.chunks];
    if (ev === 'end') this.finish();
    else this.emit(this.vad.speaking ? 'recording' : 'listening');
  }

  private keep(samples: Float32Array, ms: number) {
    this.preroll.push(samples);
    this.prerollMs += ms;
    while (this.prerollMs - ms >= PREROLL_MS && this.preroll.length > 1) {
      this.preroll.shift();
      this.prerollMs -= ms;
    }
  }

  private discard() {
    this.chunks = [];
    this.vad.reset();
  }

  private idleState(): TalkState {
    if (this.pending) return 'recognizing';
    return this.hands ? 'listening' : 'off';
  }

  private finish() {
    const audio = concat(this.chunks);
    this.chunks = [];
    this.preroll = [];
    this.prerollMs = 0;
    this.vad.reset();
    if (audio.length / this.rate < MIN_PHRASE_S) {
      this.emit(this.idleState());
      return;
    }
    const wav = encodeWav(downsample(audio, this.rate));
    this.pending += 1;
    this.emit('recognizing');
    this.hooks.onNote('', 'info');
    void this.hooks
      .recognize(wav)
      .then((text) => {
        if (text) this.hooks.onText(text);
        else this.hooks.onNote('Не расслышала — скажите ещё раз', 'info');
      })
      .catch((e: unknown) => this.hooks.onNote(e instanceof Error ? e.message : String(e), 'error'))
      .finally(() => {
        this.pending -= 1;
        if (!this.holding && this.state === 'recognizing') this.emit(this.idleState());
      });
  }

  private emit(s: TalkState) {
    this.state = s;
    this.hooks.onState(s, this.level);
  }
}

// ---------- Web Speech ----------

interface SpeechRecognitionLike {
  lang: string;
  continuous: boolean;
  interimResults: boolean;
  start(): void;
  stop(): void;
  abort(): void;
  onresult: ((e: { results: ArrayLike<ArrayLike<{ transcript: string }> & { isFinal: boolean }> }) => void) | null;
  onerror: ((e: { error: string }) => void) | null;
  onend: (() => void) | null;
}

type SpeechRecognitionCtor = new () => SpeechRecognitionLike;

export function speechRecognition(): SpeechRecognitionCtor | null {
  const g = globalThis as unknown as { SpeechRecognition?: SpeechRecognitionCtor; webkitSpeechRecognition?: SpeechRecognitionCtor };
  return g.SpeechRecognition ?? g.webkitSpeechRecognition ?? null;
}

export const NO_WEB_SPEECH = 'В этой оболочке нет распознавания Web Speech (окно Linux — WebKitGTK, Firefox): выберите движок whisper.cpp или облако в «Вид» → Компаньон';

/** Одна фраза через Web Speech: `stop()` — закончить и отдать текст. */
export function webSpeechPhrase(onText: (t: string) => void, onError: (msg: string) => void, onEnd: () => void): SpeechRecognitionLike {
  const Ctor = speechRecognition();
  if (!Ctor) throw new TalkError(NO_WEB_SPEECH);
  const r = new Ctor();
  r.lang = 'ru-RU';
  r.continuous = false;
  r.interimResults = false;
  let text = '';
  r.onresult = (e) => {
    text = Array.from(e.results)
      .map((x) => x[0]?.transcript ?? '')
      .join(' ')
      .trim();
  };
  r.onerror = (e) => {
    if (e.error === 'no-speech' || e.error === 'aborted') return;
    onError(e.error === 'not-allowed' ? micErrorText({ name: 'NotAllowedError' }, { secure: true, hasMediaDevices: true }) : `Web Speech: ${e.error}`);
  };
  r.onend = () => {
    if (text) onText(text);
    onEnd();
  };
  r.start();
  return r;
}
