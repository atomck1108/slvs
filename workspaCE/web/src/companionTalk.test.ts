// Разговор голосом: настройки устройства (по умолчанию выключен), звук → WAV 16 кГц, конец фразы по
// тишине, «держать и говорить», «без рук», компаньон не слышит себя, перебивание, понятные ошибки.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  BARGE_MS,
  downsample,
  encodeWav,
  loadTalkPrefs,
  micErrorText,
  readTalkPrefs,
  rms,
  STT_ENGINE_LABELS,
  TAIL_MS,
  TalkSession,
  Vad,
  type TalkHooks,
  type TalkState,
} from './companion/talk.ts';
import { parseWav } from './companion/voice.ts';

const here = dirname(fileURLToPath(import.meta.url));

// --- по умолчанию разговор выключен; движки панели и сервера совпадают ---
{
  assert.deepEqual(readTalkPrefs(null), { enabled: false });
  assert.deepEqual(readTalkPrefs({ enabled: 'yes' }), { enabled: false }, 'только true включает');
  assert.deepEqual(readTalkPrefs({ enabled: true }), { enabled: true });
  assert.deepEqual(loadTalkPrefs({ getItem: () => null }), { enabled: false }, 'нет записи — выключен');
  assert.deepEqual(loadTalkPrefs({ getItem: () => '{не json' }), { enabled: false });
  const rs = readFileSync(join(here, '../../../desk-rs/crates/desk-server/src/companion/stt.rs'), 'utf8');
  const m = /ENGINES: \[&str; \d\] = \[([^\]]+)\]/.exec(rs);
  assert.ok(m);
  assert.deepEqual(
    m[1].split(',').map((x) => x.trim().replace(/"/g, '')),
    Object.keys(STT_ENGINE_LABELS),
  );
}

// --- звук: 48 кГц → 16 кГц, WAV PCM 16 бит ---
{
  const sine = (n: number, rate: number, amp = 0.5, hz = 220) => Float32Array.from({ length: n }, (_, i) => amp * Math.sin((2 * Math.PI * hz * i) / rate));
  const x = sine(48000, 48000);
  const y = downsample(x, 48000);
  assert.equal(y.length, 16000);
  assert.ok(Math.abs(rms(y) - rms(x)) < 0.02, 'громкость низких частот сохраняется');
  assert.deepEqual(Array.from(downsample(Float32Array.from([1, 1, 1, 0, 0, 0]), 48000)), [1, 0], 'окно усредняется');
  assert.throws(() => downsample(x, 8000));
  const wav = encodeWav(y);
  assert.equal(wav.byteLength, 44 + 32000);
  const pcm = parseWav(wav);
  assert.equal(pcm.sampleRate, 16000);
  assert.equal(pcm.channels[0].length, 16000);
  assert.ok(Math.abs(pcm.channels[0][100] - y[100]) < 1e-3, 'отсчёты переживают WAV');
  const clip = new DataView(encodeWav(Float32Array.from([2, -2])));
  assert.equal(clip.getInt16(44, true), 0x7fff, 'перегруз обрезается');
  assert.equal(clip.getInt16(46, true), -0x8000);
}

// --- конец фразы по тишине ---
{
  const v = new Vad();
  for (let i = 0; i < 50; i++) assert.equal(v.feed(0.003, 20), null, 'тишина');
  assert.ok(v.threshold >= 0.012);
  assert.equal(v.feed(0.2, 100), null, 'щелчок — не речь');
  assert.equal(v.feed(0.001, 20), null);
  assert.equal(v.feed(0.2, 100), null);
  assert.equal(v.feed(0.2, 100), 'start', '200 мс речи — фраза началась');
  for (let i = 0; i < 8; i++) assert.equal(v.feed(0.001, 100), null, 'короткая пауза внутри фразы');
  assert.equal(v.feed(0.2, 100), null, 'речь продолжается — пауза сброшена');
  for (let i = 0; i < 8; i++) v.feed(0.001, 100);
  assert.equal(v.feed(0.001, 100), 'end', '900 мс тишины — конец фразы');
  assert.equal(v.speaking, false);
  const loud = new Vad({ maxMs: 1000 });
  for (let i = 0; i < 50; i++) loud.feed(0.02, 20);
  assert.ok(loud.threshold > 0.05, 'шумная комната поднимает порог');
  assert.equal(loud.feed(0.03, 300), null, 'шум не речь');
  assert.equal(loud.feed(0.3, 300), 'start');
  assert.equal(loud.feed(0.3, 400), null);
  assert.equal(loud.feed(0.3, 400), 'end', 'длинная фраза режется по maxMs');
}

// --- сеанс разговора ---
const RATE = 16000;
const FRAME = 320; // 20 мс
const frame = (amp: number) => Float32Array.from({ length: FRAME }, (_, i) => amp * Math.sin(i / 3));
const level = (amp: number) => rms(frame(amp));

function setup(o: { echo?: boolean; text?: string } = {}) {
  const log = {
    states: [] as TalkState[],
    texts: [] as string[],
    notes: [] as string[],
    wavs: [] as ArrayBuffer[],
    interrupts: 0,
    speaking: false,
    now: 1_000_000,
  };
  const hooks: TalkHooks = {
    speaking: () => log.speaking,
    interrupt: () => {
      log.interrupts += 1;
      log.speaking = false;
    },
    recognize: (wav) => {
      log.wavs.push(wav);
      return Promise.resolve(o.text ?? 'привет, компаньон');
    },
    onText: (t) => log.texts.push(t),
    onState: (s) => {
      if (log.states[log.states.length - 1] !== s) log.states.push(s);
    },
    onNote: (t) => {
      if (t) log.notes.push(t);
    },
  };
  const s = new TalkSession(hooks, RATE, o.echo ?? true, {}, () => log.now);
  const feed = (amp: number, n: number) => {
    for (let i = 0; i < n; i++) {
      s.frame(frame(amp), level(amp), 20);
      log.now += 20;
    }
  };
  return { s, log, feed };
}
const seconds = (wav: ArrayBuffer) => parseWav(wav).channels[0].length / RATE;
const tick = () => new Promise((r) => setTimeout(r, 0));

// «Без рук»: тишина → фраза → тишина → одна фраза на распознавание, текст — куратору.
{
  const { s, log, feed } = setup();
  s.setHandsFree(true);
  assert.equal(s.state, 'listening');
  feed(0.002, 50);
  assert.equal(log.wavs.length, 0, 'тишина не распознаётся');
  feed(0.4, 50); // 1 с речи
  assert.equal(s.state, 'recording', 'индикатор: пишу');
  feed(0.002, 50);
  assert.equal(log.wavs.length, 1, 'пауза закончила фразу');
  const sec = seconds(log.wavs[0]);
  assert.ok(sec > 1.2 && sec < 2.4, `фраза с предзаписью и хвостом паузы: ${sec} с`);
  await tick();
  assert.deepEqual(log.texts, ['привет, компаньон']);
  assert.equal(s.state, 'listening', 'после фразы снова слушает');
  assert.ok(log.states.includes('recognizing'));
}

// Компаньон говорит — микрофон себя не слушает (без подавления эха даже громко), хвост TAIL_MS тоже.
{
  const { s, log, feed } = setup({ echo: false });
  s.setHandsFree(true);
  feed(0.002, 30);
  log.speaking = true;
  feed(0.6, 100);
  assert.equal(s.state, 'muted', 'индикатор: компаньон говорит');
  assert.equal(log.interrupts, 0, 'без подавления эха голосом не перебить — это её же голос');
  log.speaking = false;
  feed(0.6, Math.floor(TAIL_MS / 20) - 2);
  assert.equal(s.state, 'muted', 'хвост эха после реплики не слушается');
  feed(0.002, 60);
  assert.equal(log.wavs.length, 0, 'свой голос не ушёл куратору');
  assert.equal(s.state, 'listening');
}

// Перебить голосом: эхо подавляется, громкая речь дольше BARGE_MS → компаньон замолкает, фраза пишется.
{
  const { s, log, feed } = setup({ echo: true });
  s.setHandsFree(true);
  feed(0.002, 50);
  log.speaking = true;
  feed(0.01, 30);
  assert.equal(log.interrupts, 0, 'тихое эхо не перебивает');
  feed(0.5, Math.ceil(BARGE_MS / 20) + 1);
  assert.equal(log.interrupts, 1, 'громкий голос перебил');
  assert.equal(s.state, 'recording');
  feed(0.5, 20);
  feed(0.002, 50);
  assert.equal(log.wavs.length, 1, 'фраза после перебивания ушла');
}

// Перебить голосом с паузами между слогами (живая речь): 160 мс громко, 80 мс тихо.
{
  const { s, log, feed } = setup({ echo: true });
  s.setHandsFree(true);
  feed(0.002, 50);
  log.speaking = true;
  for (let i = 0; i < 6 && !log.interrupts; i++) {
    feed(0.5, 8);
    feed(0.002, 4);
  }
  assert.equal(log.interrupts, 1, 'слоги с паузами перебивают');
  // Отдельные громкие щелчки (по кадру раз в полсекунды) — нет.
  const b = setup({ echo: true });
  b.s.setHandsFree(true);
  b.feed(0.002, 50);
  b.log.speaking = true;
  for (let i = 0; i < 20; i++) {
    b.feed(0.5, 1);
    b.feed(0.002, 24);
  }
  assert.equal(b.log.interrupts, 0, 'редкие щелчки не перебивают');
}

// «Держать и говорить»: нажатие перебивает компаньона; отпустили — фраза ушла; щелчок не уходит.
{
  const { s, log, feed } = setup({ echo: false });
  log.speaking = true;
  s.holdStart();
  assert.equal(log.interrupts, 1, 'кнопка перебивает');
  assert.equal(s.state, 'recording');
  feed(0.3, 40);
  feed(0.002, 10);
  assert.equal(log.wavs.length, 0, 'пока держат — без конца фразы по тишине');
  s.holdEnd();
  assert.equal(log.wavs.length, 1);
  assert.ok(Math.abs(seconds(log.wavs[0]) - 1) < 0.05);
  await tick();
  assert.equal(log.texts.length, 1);
  assert.equal(s.state, 'off', 'без «без рук» микрофон молчит');
  s.holdStart();
  feed(0.3, 5);
  s.holdEnd();
  assert.equal(log.wavs.length, 1, 'щелчок короче MIN_PHRASE_S не распознаётся');
}

// Пусто распознано — «не расслышала», куратору ничего; ошибка движка — понятным текстом.
{
  const { s, log, feed } = setup({ text: '' });
  s.holdStart();
  feed(0.3, 40);
  s.holdEnd();
  await tick();
  assert.deepEqual(log.texts, []);
  assert.match(log.notes[0], /Не расслышала/);
  const notes: string[] = [];
  const e2 = new TalkSession({ ...setupHooks(), onNote: (t) => t && notes.push(t), recognize: () => Promise.reject(new Error('whisper.cpp не найден')) }, RATE, false);
  e2.holdStart();
  for (let i = 0; i < 40; i++) e2.frame(frame(0.3), level(0.3), 20);
  e2.holdEnd();
  await tick();
  await tick();
  assert.deepEqual(notes, ['whisper.cpp не найден']);
}

function setupHooks(): TalkHooks {
  return { speaking: () => false, interrupt: () => {}, recognize: () => Promise.resolve(''), onText: () => {}, onState: () => {}, onNote: () => {} };
}

// --- понятные ошибки микрофона ---
{
  const env = { secure: true, hasMediaDevices: true };
  assert.match(micErrorText({ name: 'NotAllowedError' }, env), /запрещён/);
  assert.match(micErrorText({ name: 'NotFoundError' }, env), /не найден/);
  assert.match(micErrorText({ name: 'NotReadableError' }, env), /занят/);
  assert.match(micErrorText(null, { secure: false, hasMediaDevices: false }), /https/);
  assert.match(micErrorText(null, { secure: true, hasMediaDevices: false }), /нет доступа/);
}

console.log('companionTalk: ok');
