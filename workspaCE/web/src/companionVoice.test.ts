// Голос компаньона: очередь реплик, выбор режима рта, громкость → рот, разбор WAV, одна вкладка,
// настройки устройства (по умолчанию выключен).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { claimSay, CLAIM_KEY, ENGINE_LABELS, MOUTH_GATE, mouthMode, mouthOpen, parseWav, readPrefs, rmsOf, SayQueue, type SayItem } from './companion/voice.ts';

const here = dirname(fileURLToPath(import.meta.url));

// --- настройки устройства: голос выключен, пока владелец не включит ---
{
  assert.deepEqual(readPrefs(null), { enabled: false, volume: 0.8 });
  assert.deepEqual(readPrefs({ enabled: 'yes', volume: 7 }), { enabled: false, volume: 1 }, 'только true включает');
  assert.deepEqual(readPrefs({ enabled: true, volume: 0.3 }), { enabled: true, volume: 0.3 });
  const rs = readFileSync(join(here, '../../../desk-rs/crates/desk-server/src/companion/voice.rs'), 'utf8');
  const m = /ENGINES: \[&str; \d\] = \[([^\]]+)\]/.exec(rs);
  assert.ok(m);
  assert.deepEqual(
    m[1].split(',').map((x) => x.trim().replace(/"/g, '')),
    Object.keys(ENGINE_LABELS),
    'движки панели и сервера совпадают',
  );
}

// --- выбор режима рта ---
{
  assert.equal(mouthMode({ audio: true, analyser: true, text: true }), 'volume', 'звук и анализатор — по громкости');
  assert.equal(mouthMode({ audio: true, analyser: false, text: true }), 'letters', 'нет анализатора (Web Speech) — по буквам');
  assert.equal(mouthMode({ audio: false, analyser: false, text: true }), 'letters', 'голос выключен — по буквам, как раньше');
  assert.equal(mouthMode({ audio: false, analyser: true, text: false }), 'none');
}

// --- громкость → рот: в паузах закрыт ---
{
  assert.equal(rmsOf(new Uint8Array(512).fill(128)), 0, 'тишина');
  const loud = Uint8Array.from({ length: 512 }, (_, i) => (i % 2 ? 128 + 64 : 128 - 64));
  assert.ok(Math.abs(rmsOf(loud) - 0.5) < 1e-9);
  assert.equal(mouthOpen(0), 0);
  assert.equal(mouthOpen(MOUTH_GATE * 0.9), 0, 'шум ниже порога рот не открывает');
  assert.equal(mouthOpen(Number.NaN), 0);
  assert.ok(mouthOpen(0.1) > 0.4 && mouthOpen(0.1) < 1, `речь открывает рот: ${mouthOpen(0.1)}`);
  assert.equal(mouthOpen(0.5), 1, 'громко — открыт полностью');
  assert.ok(mouthOpen(0.06) < mouthOpen(0.1), 'тише — меньше');
}

// --- WAV ---
{
  const wav = (bits: 16 | 24, samples: number[], dataSize?: number) => {
    const bytes = bits / 8;
    const b = new ArrayBuffer(44 + samples.length * bytes);
    const v = new DataView(b);
    const str = (at: number, s: string) => [...s].forEach((c, i) => v.setUint8(at + i, c.charCodeAt(0)));
    str(0, 'RIFF');
    v.setUint32(4, 36 + samples.length * bytes, true);
    str(8, 'WAVE');
    str(12, 'fmt ');
    v.setUint32(16, 16, true);
    v.setUint16(20, 1, true);
    v.setUint16(22, 1, true);
    v.setUint32(24, 22050, true);
    v.setUint32(28, 22050 * bytes, true);
    v.setUint16(32, bytes, true);
    v.setUint16(34, bits, true);
    str(36, 'data');
    v.setUint32(40, dataSize ?? samples.length * bytes, true);
    samples.forEach((s, i) => {
      if (bits === 16) v.setInt16(44 + i * 2, s, true);
      else {
        v.setUint8(44 + i * 3, s & 0xff);
        v.setUint8(44 + i * 3 + 1, (s >> 8) & 0xff);
        v.setInt8(44 + i * 3 + 2, s >> 16);
      }
    });
    return b;
  };
  const p = parseWav(wav(16, [0, 16384, -32768, 32767]));
  assert.equal(p.sampleRate, 22050);
  assert.deepEqual([...p.channels[0]], [0, 0.5, -1, 32767 / 32768]);
  assert.equal(parseWav(wav(16, [1, 2, 3], 0xffffffff)).channels[0].length, 3, 'потоковый WAV: размер «до конца»');
  assert.deepEqual([...parseWav(wav(24, [-4194304])).channels[0]], [-0.5]);
  assert.throws(() => parseWav(new TextEncoder().encode('{"error":"x"}').buffer as ArrayBuffer), /не WAV/);
}

// --- одна вкладка: реплику берёт первая ---
{
  const mem = new Map<string, string>();
  const storage = { getItem: (k: string) => mem.get(k) ?? null, setItem: (k: string, v: string) => void mem.set(k, v) };
  assert.equal(claimSay('a:0', storage, 1000), true, 'первая вкладка берёт');
  assert.equal(claimSay('a:0', storage, 1200), false, 'вторая — нет: звук не играет дважды');
  assert.equal(claimSay('a:1', storage, 1300), true, 'следующая реплика — снова свободна');
  assert.equal(claimSay('a:0', storage, 1000 + 6 * 60_000), true, 'старые записи забываются');
  mem.set(CLAIM_KEY, 'not json');
  assert.equal(claimSay('b:0', storage, 1), true, 'битая запись не мешает');
  assert.equal(claimSay('x', null), true, 'без хранилища — играем');
}

// --- очередь: не перебивает, хвост ограничен, прерывание явное ---
{
  const log: string[] = [];
  const gates = new Map<string, () => void>();
  const q = new SayQueue<SayItem>(
    (item, signal) =>
      new Promise<void>((resolve) => {
        log.push(`start ${item.id}`);
        const end = () => {
          log.push(`${signal.aborted ? 'cut' : 'end'} ${item.id}`);
          resolve();
        };
        gates.set(item.id, end);
        signal.addEventListener('abort', end);
      }),
    2,
  );
  const tick = () => new Promise((r) => setTimeout(r, 0));
  assert.equal(q.push({ id: '1', text: 'раз' }), true);
  assert.equal(q.push({ id: '1', text: 'раз' }), false, 'одна реплика — один раз');
  q.push({ id: '2', text: 'два' });
  await tick();
  assert.deepEqual(log, ['start 1'], 'вторая ждёт, первая не прервана');
  assert.equal(q.speaking?.id, '1');
  q.push({ id: '3', text: 'три' });
  q.push({ id: '4', text: 'четыре' });
  assert.deepEqual(
    q.waiting.map((i) => i.id),
    ['3', '4'],
    'ждущих не больше max: самая старая выпала',
  );
  gates.get('1')!();
  await tick();
  assert.deepEqual(log, ['start 1', 'end 1', 'start 3'], 'договорила — следующая');
  q.stop();
  await tick();
  assert.deepEqual(log, ['start 1', 'end 1', 'start 3', 'cut 3'], 'стоп прерывает текущую и сбрасывает очередь');
  assert.equal(q.speaking, null);
  assert.deepEqual(q.waiting, []);

  // Ошибка движка не останавливает очередь.
  const order: string[] = [];
  const q2 = new SayQueue<SayItem>(async (item) => {
    order.push(item.id);
    if (item.id === 'bad') throw new Error('engine down');
  });
  q2.push({ id: 'bad', text: '' });
  q2.push({ id: 'good', text: '' });
  await tick();
  await tick();
  assert.deepEqual(order, ['bad', 'good']);
}

console.log('companion voice: ok');
