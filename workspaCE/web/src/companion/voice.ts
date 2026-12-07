// Голос компаньона в панели: реплики `[say: …]` озвучивает сервер (`/api/companion/voice/say`, WAV),
// панель сама разбирает WAV в AudioBuffer (без декодеров WebKitGTK/GStreamer) и играет через Web Audio;
// AnalyserNode даёт громкость — по ней открывается рот. Движок «browser» — Web Speech самой страницы
// (рот по буквам). Голос включает владелец на устройстве (по умолчанию выключен): выключен — ни звука,
// ни запросов к движку. Без three.js и React: грузится и в основной чанк («Вид» → «Проверить голос»).
// Чистые функции и очередь — тест: companionVoice.test.ts.

export type VoiceEngine = 'piper' | 'openai' | 'browser';

/** Движок, голос и скорость — общие (сервер, `settings.json` компаньона). */
export interface VoiceConfig {
  engine: VoiceEngine;
  voice: string;
  rate: number;
}

/** Вкл/выкл и громкость — на этом устройстве (localStorage). */
export interface VoicePrefs {
  enabled: boolean;
  volume: number;
}

export const VOICE_PREFS_KEY = 'desk.companion.voice';
export const DEFAULT_PREFS: VoicePrefs = { enabled: false, volume: 0.8 };
export const DEFAULT_CONFIG: VoiceConfig = { engine: 'piper', voice: '', rate: 1 };
export const ENGINE_LABELS: Record<VoiceEngine, string> = {
  piper: 'Piper (локально, на сервере панели)',
  openai: 'Облако (OpenAI-совместимый /v1/audio/speech)',
  browser: 'Браузер (Web Speech)',
};

/** Настройки устройства из сохранённого значения: по умолчанию голос выключен. */
export function readPrefs(raw: unknown): VoicePrefs {
  const o = (raw && typeof raw === 'object' ? raw : {}) as Partial<VoicePrefs>;
  const volume = typeof o.volume === 'number' && Number.isFinite(o.volume) ? Math.min(1, Math.max(0, o.volume)) : DEFAULT_PREFS.volume;
  return { enabled: o.enabled === true, volume };
}

export function loadPrefs(storage: Pick<Storage, 'getItem'> | null = globalThis.localStorage ?? null): VoicePrefs {
  try {
    const raw = storage?.getItem(VOICE_PREFS_KEY);
    return readPrefs(raw ? JSON.parse(raw) : null);
  } catch {
    return { ...DEFAULT_PREFS };
  }
}

/** Событие окна: настройки голоса на устройстве поменялись (в этой же вкладке). */
export const PREFS_EVENT = 'desk-voice-prefs';

export function savePrefs(p: VoicePrefs) {
  try {
    localStorage.setItem(VOICE_PREFS_KEY, JSON.stringify(readPrefs(p)));
  } catch {
    // приватный режим — живём без сохранения
  }
  window.dispatchEvent(new Event(PREFS_EVENT));
}

// ---------- WAV ----------

export interface Pcm {
  sampleRate: number;
  /** Каналы, отсчёты −1…1. */
  channels: Float32Array[];
}

/**
 * WAV (PCM 16/24/32 бит или float32) → отсчёты. Размер `data` у потокового WAV бывает 0 или
 * 0xFFFFFFFF («до конца файла»), поэтому он ограничивается длиной буфера.
 */
export function parseWav(buf: ArrayBuffer): Pcm {
  const v = new DataView(buf);
  const tag = (at: number) => String.fromCharCode(v.getUint8(at), v.getUint8(at + 1), v.getUint8(at + 2), v.getUint8(at + 3));
  if (buf.byteLength < 12 || tag(0) !== 'RIFF' || tag(8) !== 'WAVE') throw new Error('Это не WAV');
  let at = 12;
  let fmt: { format: number; channels: number; rate: number; bits: number } | null = null;
  while (at + 8 <= buf.byteLength) {
    const id = tag(at);
    let size = v.getUint32(at + 4, true);
    const body = at + 8;
    if (id === 'fmt ') {
      fmt = { format: v.getUint16(body, true), channels: v.getUint16(body + 2, true), rate: v.getUint32(body + 4, true), bits: v.getUint16(body + 14, true) };
      if (fmt.format === 0xfffe && size >= 26) fmt.format = v.getUint16(body + 24, true);
    } else if (id === 'data') {
      if (!fmt) throw new Error('WAV без fmt');
      if (size === 0 || body + size > buf.byteLength) size = buf.byteLength - body;
      const { format, channels: n, bits } = fmt;
      if (n < 1 || n > 8 || !fmt.rate) throw new Error('WAV: странный формат');
      const bytes = bits / 8;
      if (!((format === 1 && (bits === 16 || bits === 24 || bits === 32)) || (format === 3 && bits === 32))) throw new Error(`WAV: формат ${format}/${bits} бит не поддержан`);
      const frames = Math.floor(size / (bytes * n));
      const channels = Array.from({ length: n }, () => new Float32Array(frames));
      let p = body;
      for (let i = 0; i < frames; i++) {
        for (let c = 0; c < n; c++) {
          let s: number;
          if (format === 3) s = v.getFloat32(p, true);
          else if (bits === 16) s = v.getInt16(p, true) / 32768;
          else if (bits === 24) s = ((v.getUint8(p) | (v.getUint8(p + 1) << 8) | (v.getInt8(p + 2) << 16)) as number) / 8388608;
          else s = v.getInt32(p, true) / 2147483648;
          channels[c][i] = s;
          p += bytes;
        }
      }
      return { sampleRate: fmt.rate, channels };
    }
    at = body + size + (size & 1);
  }
  throw new Error('WAV без данных');
}

// ---------- Рот ----------

/**
 * Рот: `volume` — по громкости звука (AnalyserNode), `letters` — по буквам текста (звука нет:
 * голос выключен, движок Web Speech, анализатор не создался или движок ошибся), `none` — молчит.
 */
export type MouthMode = 'volume' | 'letters' | 'none';

export function mouthMode(o: { audio: boolean; analyser: boolean; text: boolean }): MouthMode {
  if (o.audio && o.analyser) return 'volume';
  if (o.text) return 'letters';
  return 'none';
}

/** Громкость (RMS 0…1) по байтам `getByteTimeDomainData` (128 — тишина). */
export function rmsOf(buf: ArrayLike<number>): number {
  if (!buf.length) return 0;
  let sum = 0;
  for (let i = 0; i < buf.length; i++) sum += ((buf[i] - 128) / 128) ** 2;
  return Math.sqrt(sum / buf.length);
}

/** Тише этого — пауза: рот закрыт (шум и хвосты фраз не шевелят губы). */
export const MOUTH_GATE = 0.02;

/** Насколько открыт рот 0…1 при громкости `rms`. */
export function mouthOpen(rms: number): number {
  if (!(rms > MOUTH_GATE)) return 0;
  return Math.min(1, (rms - MOUTH_GATE) * 7);
}

// ---------- Очередь ----------

export interface SayItem {
  /** id ответа куратора + номер реплики: одна реплика не звучит дважды. */
  id: string;
  text: string;
}

/**
 * Очередь реплик: новая не перебивает текущую на полуслове, а ждёт; ждущих не больше `max`
 * (лишние — самые старые — выпадают, чтобы голос не отставал от ленты). Прервать — только явно:
 * `stop()` (кнопка «Замолчать», команда `stop-speaking`).
 */
export class SayQueue<T extends SayItem = SayItem> {
  private pending: T[] = [];
  private seen = new Set<string>();
  private current: { item: T; abort: AbortController } | null = null;

  constructor(
    private play: (item: T, signal: AbortSignal) => Promise<void>,
    private max = 3,
  ) {}

  /** Поставить реплику; `false` — такая уже была. */
  push(item: T): boolean {
    if (this.seen.has(item.id)) return false;
    this.seen.add(item.id);
    if (this.seen.size > 500) this.seen = new Set([...this.seen].slice(-250));
    this.pending.push(item);
    while (this.pending.length > this.max) this.pending.shift();
    if (!this.current) void this.next();
    return true;
  }

  /** Замолчать: текущая прерывается, ждущие сбрасываются. */
  stop() {
    this.pending = [];
    this.current?.abort.abort();
  }

  get speaking(): T | null {
    return this.current?.item ?? null;
  }

  get waiting(): readonly T[] {
    return this.pending;
  }

  private async next() {
    const item = this.pending.shift();
    if (!item) {
      this.current = null;
      return;
    }
    const abort = new AbortController();
    this.current = { item, abort };
    try {
      await this.play(item, abort.signal);
    } catch {
      // ошибку движка показывает `play`; очередь идёт дальше
    }
    this.current = null;
    await this.next();
  }
}

// ---------- Одна вкладка ----------

export const CLAIM_KEY = 'desk.companion.voice.claims';
/** Фоновая вкладка ждёт столько, мс: видимая успевает взять реплику первой. */
export const HIDDEN_DELAY = 700;
const CLAIM_TTL = 5 * 60_000;

/**
 * Взять реплику себе: звучит только во вкладке, взявшей её первой (две вкладки панели не
 * говорят одно и то же дважды). `false` — уже взята другой.
 */
export function claimSay(id: string, storage: Pick<Storage, 'getItem' | 'setItem'> | null, now = Date.now()): boolean {
  if (!storage) return true;
  let list: { id: string; at: number }[] = [];
  try {
    const raw = JSON.parse(storage.getItem(CLAIM_KEY) ?? '[]') as unknown;
    if (Array.isArray(raw)) list = raw.filter((c): c is { id: string; at: number } => !!c && typeof c.id === 'string' && typeof c.at === 'number');
  } catch {
    list = [];
  }
  list = list.filter((c) => now - c.at < CLAIM_TTL);
  if (list.some((c) => c.id === id)) return false;
  list.push({ id, at: now });
  try {
    storage.setItem(CLAIM_KEY, JSON.stringify(list.slice(-50)));
  } catch {
    // без хранилища — играем
  }
  return true;
}

// ---------- Проигрыватель ----------

export class VoiceError extends Error {
  constructor(
    message: string,
    /** `blocked` — браузер не дал играть звук без щелчка по странице. */
    public kind: 'engine' | 'blocked' | 'unsupported' = 'engine',
  ) {
    super(message);
  }
}

/** Как звучит реплика: громкость для рта (`null` — звука для анализатора нет, рот по буквам). */
export interface Playback {
  level: (() => number) | null;
  /** Длительность звука, с (Web Speech — не знает). */
  duration: number | null;
}

/** Звук движка сервера (WAV). Ошибка — `VoiceError` с текстом сервера. */
export async function fetchSpeech(text: string, cfg: Partial<VoiceConfig>, signal?: AbortSignal): Promise<ArrayBuffer> {
  let res: Response;
  try {
    res = await fetch('/api/companion/voice/say', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ text, engine: cfg.engine, voice: cfg.voice, rate: cfg.rate }),
      signal,
    });
  } catch (e) {
    if (signal?.aborted) throw e;
    throw new VoiceError('Голос: сервер панели недоступен');
  }
  if (!res.ok) {
    let msg = `HTTP ${res.status}`;
    try {
      const j = (await res.json()) as { error?: string };
      if (j.error) msg = j.error;
    } catch {
      // не JSON
    }
    throw new VoiceError(msg);
  }
  return res.arrayBuffer();
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Женский русский голос Web Speech (по имени из настроек или угадать). */
function pickBrowserVoice(name: string): SpeechSynthesisVoice | null {
  const all = speechSynthesis.getVoices();
  if (name) {
    const v = all.find((x) => x.name === name);
    if (v) return v;
  }
  const ru = all.filter((v) => v.lang.toLowerCase().startsWith('ru'));
  return ru.find((v) => /female|жен|irina|milena|anna|svetlana|elena|alena|katya|daria|dariya|ekaterina|google/i.test(v.name)) ?? ru[0] ?? null;
}

/** Голоса Web Speech на русском (для выбора в «Вид»). */
export function browserVoices(): string[] {
  if (typeof speechSynthesis === 'undefined') return [];
  return speechSynthesis
    .getVoices()
    .filter((v) => v.lang.toLowerCase().startsWith('ru'))
    .map((v) => v.name);
}

/**
 * Проигрыватель: один AudioContext на страницу (создаётся только при первой реплике — при
 * выключенном голосе его нет), звук → громкость → анализатор → динамики.
 */
export class VoicePlayer {
  private ctx: AudioContext | null = null;

  /** Сказать `text`; `onStart` — звук пошёл (для рта и облачка). Резолвится, когда договорила или прервали. */
  async say(text: string, cfg: VoiceConfig, volume: number, signal: AbortSignal, onStart: (p: Playback) => void): Promise<void> {
    if (cfg.engine === 'browser') return this.sayBrowser(text, cfg, volume, signal, onStart);
    const wav = await fetchSpeech(text, cfg, signal);
    if (signal.aborted) return;
    const pcm = parseWav(wav);
    const ctx = await this.context();
    const buffer = ctx.createBuffer(pcm.channels.length, pcm.channels[0].length, pcm.sampleRate);
    pcm.channels.forEach((ch, i) => buffer.getChannelData(i).set(ch));
    const src = ctx.createBufferSource();
    src.buffer = buffer;
    const gain = ctx.createGain();
    gain.gain.value = Math.max(0, Math.min(1, volume));
    let level: (() => number) | null = null;
    src.connect(gain);
    try {
      // Звук → громкость → анализатор → динамики: Chrome не считает анализатор, который никуда не
      // подключён. Громкость для рта — до регулятора: тихий звук всё равно открывает рот.
      const an = ctx.createAnalyser();
      an.fftSize = 1024;
      const buf = new Uint8Array(new ArrayBuffer(an.fftSize));
      gain.connect(an);
      an.connect(ctx.destination);
      const g = Math.max(gain.gain.value, 0.05);
      level = () => {
        an.getByteTimeDomainData(buf);
        return rmsOf(buf) / g;
      };
    } catch {
      level = null;
      gain.connect(ctx.destination);
    }
    await new Promise<void>((resolve) => {
      const done = () => {
        signal.removeEventListener('abort', stop);
        resolve();
      };
      const stop = () => {
        try {
          src.stop();
        } catch {
          // уже остановлен
        }
      };
      src.onended = done;
      signal.addEventListener('abort', stop);
      src.start();
      onStart({ level, duration: buffer.duration });
    });
    src.disconnect();
    gain.disconnect();
  }

  private async context(): Promise<AudioContext> {
    const AC = globalThis.AudioContext ?? (globalThis as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AC) throw new VoiceError('В этой оболочке нет Web Audio: голос недоступен', 'unsupported');
    this.ctx ??= new AC();
    if (this.ctx.state !== 'running') {
      // Без щелчка по странице Chrome не даёт играть звук: resume() ждёт жеста бесконечно.
      await Promise.race([this.ctx.resume().catch(() => undefined), sleep(400)]);
    }
    if (this.ctx.state !== 'running') throw new VoiceError('Звук заблокирован браузером: щёлкните по странице — следующая реплика зазвучит', 'blocked');
    return this.ctx;
  }

  private sayBrowser(text: string, cfg: VoiceConfig, volume: number, signal: AbortSignal, onStart: (p: Playback) => void): Promise<void> {
    if (typeof speechSynthesis === 'undefined' || typeof SpeechSynthesisUtterance === 'undefined') {
      return Promise.reject(new VoiceError('В этой оболочке нет Web Speech (окно Linux — WebKitGTK): выберите движок Piper', 'unsupported'));
    }
    return new Promise<void>((resolve, reject) => {
      const u = new SpeechSynthesisUtterance(text);
      u.lang = 'ru-RU';
      u.rate = cfg.rate;
      u.volume = Math.max(0, Math.min(1, volume));
      const v = pickBrowserVoice(cfg.voice);
      if (v) u.voice = v;
      const stop = () => speechSynthesis.cancel();
      const finish = (err?: VoiceError) => {
        signal.removeEventListener('abort', stop);
        if (err) reject(err);
        else resolve();
      };
      u.onstart = () => onStart({ level: null, duration: null });
      u.onend = () => finish();
      u.onerror = (e) => finish(e.error === 'canceled' || e.error === 'interrupted' ? undefined : new VoiceError(`Web Speech: ${e.error}`));
      signal.addEventListener('abort', stop);
      speechSynthesis.speak(u);
    });
  }

  dispose() {
    void this.ctx?.close().catch(() => undefined);
    this.ctx = null;
  }
}
