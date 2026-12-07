// Инициатива компаньона: поводы, лимит частоты, набор текста, ночь, выключатель и живые реплики —
// на фиктивном времени (движок без таймеров и браузера).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  blocked,
  dayPart,
  daysUntil,
  factKey,
  factTopic,
  greetingKey,
  DEFAULT_INITIATIVE,
  Initiative,
  initiativeConfig,
  isNight,
  pickRecall,
  PLAIN_REPEAT_MS,
  recallKind,
  STORE_KEY,
  type InitiativeConfig,
  type InitiativeCue,
  type Occasion,
  type OwnerFact,
} from './companion/initiative.ts';
import { GREETINGS, LINES, pickLine, REMEMBER } from './companion/initiativeLines.ts';

const MIN = 60_000;
/** Полдень 3 декабря 2026 (местное время). */
const T0 = new Date(2026, 11, 3, 12, 0, 0).getTime();

class MemStore {
  data = new Map<string, string>();
  getItem(k: string) {
    return this.data.get(k) ?? null;
  }
  setItem(k: string, v: string) {
    this.data.set(k, v);
  }
}

function rig(cfg: Partial<InitiativeConfig> = {}, opts: { store?: MemStore; start?: number; hour?: (now: number) => number; live?: () => Promise<{ text: string; emotion?: 'happy' | null }> } = {}) {
  const said: InitiativeCue[] = [];
  const asked: { occasion: Occasion; detail: string }[] = [];
  const store = opts.store ?? new MemStore();
  const e = new Initiative(
    {
      store,
      hour: opts.hour ?? ((now) => new Date(now).getHours()),
      fetchLine: (occasion, detail) => {
        asked.push({ occasion, detail });
        return opts.live ? opts.live() : Promise.reject(new Error('нет модели'));
      },
      emit: (c) => said.push(c),
      random: () => 0,
    },
    opts.start ?? T0,
  );
  e.cfg = { ...DEFAULT_INITIATIVE, ...cfg };
  return { e, said, asked, store };
}

async function main() {
  // ---------- чистые функции ----------
  assert.equal(dayPart(7), 'morning');
  assert.equal(dayPart(13), 'day');
  assert.equal(dayPart(19), 'evening');
  assert.equal(dayPart(2), 'night');
  assert.equal(dayPart(23), 'night');
  assert.equal(isNight(23, { nightFrom: 23, nightTo: 8 }), true);
  assert.equal(isNight(3, { nightFrom: 23, nightTo: 8 }), true);
  assert.equal(isNight(8, { nightFrom: 23, nightTo: 8 }), false);
  assert.equal(isNight(13, { nightFrom: 1, nightTo: 5 }), false);
  assert.equal(isNight(2, { nightFrom: 1, nightTo: 5 }), true);
  assert.equal(isNight(2, { nightFrom: 4, nightTo: 4 }), false, 'пустая ночь');
  assert.deepEqual(initiativeConfig({}), DEFAULT_INITIATIVE, 'старый сервер без поля');
  const g = { now: T0, hour: 12, visible: true, lastTyping: null, draftSince: null, lastSpoke: null };
  assert.equal(blocked(DEFAULT_INITIATIVE, g), null);
  assert.equal(blocked({ ...DEFAULT_INITIATIVE, enabled: false }, g), 'off');
  assert.equal(blocked(DEFAULT_INITIATIVE, { ...g, hour: 2 }), 'night');
  assert.equal(blocked({ ...DEFAULT_INITIATIVE, quietNight: false }, { ...g, hour: 2 }), null, 'тишина ночью выключена — говорит');
  assert.equal(blocked(DEFAULT_INITIATIVE, { ...g, visible: false }), 'hidden');
  assert.equal(blocked(DEFAULT_INITIATIVE, { ...g, lastTyping: T0 - 3000 }), 'typing');
  assert.equal(blocked(DEFAULT_INITIATIVE, { ...g, lastTyping: T0 - 11_000 }), null);
  assert.equal(blocked(DEFAULT_INITIATIVE, { ...g, draftSince: T0 - MIN }), 'typing', 'черновик в поле — печатает');
  assert.equal(blocked(DEFAULT_INITIATIVE, { ...g, lastSpoke: T0 - 19 * MIN }), 'gap');
  assert.equal(blocked(DEFAULT_INITIATIVE, { ...g, lastSpoke: T0 - 20 * MIN }), null);

  // Локальные фразы: подстановка задачи, без повтора подряд, нейтральные (без стиля владельца).
  const first = pickLine(LINES.done, '#12', null, () => 0);
  assert.match(first.text, /#12/, 'номер задачи подставлен');
  assert.notEqual(pickLine(LINES.done, '#12', first.text, () => 0).text, first.text, 'не та же фраза подряд');
  const all = [...Object.values(LINES), ...Object.values(GREETINGS)].flatMap((s) => s.lines).join('\n');
  assert.doesNotMatch(all, /хозя|шлюш|секс|милый|котик|детка/i, 'локальные фразы — нейтральные');

  // ---------- приветствие по времени суток: один раз за период ----------
  {
    const store = new MemStore();
    const { e, said } = rig({}, { store, hour: () => 8, start: T0 });
    assert.equal(await e.tick(T0), true);
    assert.equal(said[0].occasion, 'greeting');
    assert.ok(GREETINGS.morning.lines.includes(said[0].say), said[0].say);
    assert.match(said[0].sayId, /^init:/, 'голос — по sayId (звучит, только если владелец его включил)');
    // Вторая вкладка в тот же период не здоровается, даже когда лимит прошёл.
    const two = rig({}, { store, hour: () => 8, start: T0 + 30 * MIN });
    assert.equal(await two.e.tick(T0 + 30 * MIN), false);
    assert.equal(two.said.length, 0);
    // Вечером — снова.
    const three = rig({}, { store, hour: () => 19, start: T0 + 60 * MIN });
    assert.equal(await three.e.tick(T0 + 60 * MIN), true);
    assert.ok(GREETINGS.evening.lines.includes(three.said[0].say));
    // Ночь через полночь — одно приветствие.
    const nightStore = new MemStore();
    const late = new Date(2026, 11, 3, 23, 30).getTime();
    const a = rig({ quietNight: false }, { store: nightStore, start: late });
    assert.equal(await a.e.tick(late), true);
    const after = late + 60 * MIN;
    const b = rig({ quietNight: false }, { store: nightStore, start: after });
    assert.equal(await b.e.tick(after), false, 'после полуночи та же ночь — не здоровается снова');
    assert.equal(greetingKey(late, 23), greetingKey(after, 0));
    assert.notEqual(greetingKey(after, 0), greetingKey(after + 8 * 60 * MIN, 8));
    // Ночью с тишиной по настройке — молчит.
    const night = rig({}, { hour: () => 2 });
    assert.equal(await night.e.tick(T0), false);
  }

  // ---------- тишина и лимит частоты ----------
  {
    const { e, said, store } = rig({ silenceMinutes: 0.2, gapMinutes: 0.5 });
    store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    assert.equal(await e.tick(T0 + 0.1 * MIN), false, 'тишина ещё короткая');
    assert.equal(await e.tick(T0 + 0.2 * MIN), true, 'тишина');
    assert.equal(said.at(-1)?.occasion, 'silence');
    // Следующая тишина наступила, но лимит 0.5 мин не прошёл.
    assert.equal(await e.tick(T0 + 0.45 * MIN), false, 'лимит частоты');
    assert.equal(e.block(T0 + 0.45 * MIN), 'gap');
    assert.equal(await e.tick(T0 + 0.7 * MIN), true, 'лимит прошёл');
    assert.equal(said.length, 2);
    // Лимит общий для вкладок: другая вкладка с тем же хранилищем молчит.
    const other = rig({ silenceMinutes: 0.01, gapMinutes: 0.5 }, { store, start: T0 });
    assert.equal(await other.e.tick(T0 + 0.8 * MIN), false);
    assert.equal(other.e.block(T0 + 0.8 * MIN), 'gap');
    // За 10 фиктивных минут при тике раз в 3 с — не больше реплики за 0.5 мин.
    const many = rig({ silenceMinutes: 0.05, gapMinutes: 0.5 });
    many.store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    for (let t = T0; t <= T0 + 10 * MIN; t += 3000) await many.e.tick(t);
    assert.ok(many.said.length >= 18 && many.said.length <= 21, `реплик: ${many.said.length}`);
  }

  // ---------- набор текста: молчит ----------
  {
    const { e, said, store } = rig({ silenceMinutes: 0.1, gapMinutes: 0.1 });
    store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    e.typing(T0 + 5 * MIN);
    assert.equal(await e.tick(T0 + 5 * MIN + 2000), false, 'печатает');
    assert.equal(e.board('done', '#3', { emotion: 'happy' }, T0 + 5 * MIN + 2000), false, 'и о доске молчит');
    e.draft(true, T0 + 5 * MIN);
    assert.equal(e.block(T0 + 5 * MIN + 30_000), 'typing', 'черновик в поле куратора');
    e.draft(false, T0 + 5 * MIN + 40_000);
    assert.equal(await e.tick(T0 + 5 * MIN + 40_000 + 0.1 * MIN), true, 'отправил и молчит — снова тишина');
    assert.equal(said.length, 1);
  }

  // ---------- выключатель всё отключает ----------
  {
    const { e, said, asked } = rig({ enabled: false, live: true, silenceMinutes: 0.05, gapMinutes: 0.05, awayMinutes: 0.05, workMinutes: 0.05 });
    e.setWorking([{ id: 'a', working: true, label: '#1' }], T0);
    for (let t = T0; t <= T0 + 5 * MIN; t += 3000) await e.tick(t);
    await e.visibility(false, T0 + 6 * MIN);
    await e.visibility(true, T0 + 9 * MIN);
    assert.equal(e.board('done', '#1', {}, T0 + 9 * MIN), false);
    assert.equal(e.board('failed', '#1', {}, T0 + 9 * MIN), false);
    assert.deepEqual([said.length, asked.length], [0, 0], 'выключено — ни реплик, ни запросов');
  }

  // ---------- доска: влита, упала, долго работает ----------
  {
    const { e, said, store } = rig({ gapMinutes: 1, workMinutes: 2 });
    store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    assert.equal(e.board('done', '#7', { emotion: 'happy', motion: 'tummy' }, T0), true);
    await Promise.resolve();
    assert.deepEqual([said[0].occasion, said[0].emotion, said[0].motion], ['done', 'happy', 'tummy']);
    assert.match(said[0].say, /#7/);
    assert.equal(e.board('failed', '#8', { emotion: 'sad' }, T0 + 0.5 * MIN), false, 'лимит: реакция доски как раньше');
    assert.equal(e.board('failed', '#8', { emotion: 'sad' }, T0 + 1 * MIN), true);
    await Promise.resolve();
    assert.equal(said[1].occasion, 'failed');
    assert.match(said[1].say, /#8/);
    e.pulse('t9', 'working', '#9', T0 + 1 * MIN);
    assert.equal(await e.tick(T0 + 2.5 * MIN), false, 'работает недолго');
    assert.equal(await e.tick(T0 + 3 * MIN), true);
    assert.equal(said[2].occasion, 'work');
    assert.match(said[2].say, /#9/);
    assert.equal(await e.tick(T0 + 4.5 * MIN), false, 'о той же задаче — один раз');
    assert.equal(said.length, 3);
  }

  // ---------- вернулся после отсутствия ----------
  {
    const { e, said, store } = rig({ awayMinutes: 1, gapMinutes: 0.1 });
    store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    await e.visibility(false, T0);
    assert.equal(await e.tick(T0 + 40 * MIN), false, 'окно скрыто — тишина не считается');
    assert.equal(await e.visibility(true, T0 + 0.5 * MIN), false, 'отошёл ненадолго');
    await e.visibility(false, T0 + MIN);
    assert.equal(await e.visibility(true, T0 + 3 * MIN), true);
    assert.equal(said.at(-1)?.occasion, 'return');
  }

  // ---------- живые реплики: только когда включены, иначе ни одного запроса ----------
  {
    const off = rig({ silenceMinutes: 0.1 });
    off.store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    await off.e.tick(T0 + MIN);
    assert.equal(off.said.length, 1);
    assert.equal(off.asked.length, 0, 'живые выключены — запросов нет');

    const on = rig({ live: true, silenceMinutes: 0.1 }, { live: () => Promise.resolve({ text: 'Живая фраза', emotion: 'happy' }) });
    on.store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    assert.equal(await on.e.tick(T0 + MIN), true);
    assert.deepEqual([on.said[0].say, on.said[0].emotion], ['Живая фраза', 'happy']);
    assert.equal(on.asked[0].occasion, 'silence');
    assert.match(on.asked[0].detail, /time of day: afternoon/);

    const broken = rig({ live: true, silenceMinutes: 0.1 });
    broken.store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    assert.equal(await broken.e.tick(T0 + MIN), true, 'модель недоступна — локальная фраза');
    assert.ok(LINES.silence.lines.includes(broken.said[0].say));

    // Начал печатать, пока ждали модель — промолчать.
    let release: (v: { text: string }) => void = () => {};
    const slow = rig({ live: true, silenceMinutes: 0.1 }, { live: () => new Promise((r) => (release = r)) });
    slow.store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    const pending = slow.e.tick(T0 + MIN);
    slow.e.typing(T0 + MIN + 500);
    release({ text: 'поздно' });
    assert.equal(await pending, false);
    assert.equal(slow.said.length, 0);
  }

  // ---------- вспомнить факт о хозяине (факты выдуманные) ----------
  {
    assert.equal(daysUntil('2026-12-03', T0), 0);
    assert.equal(daysUntil('2026-12-05', T0), 2);
    assert.equal(daysUntil('2026-11-30', T0), -3);
    assert.equal(daysUntil(null, T0), null);
    assert.equal(recallKind(0), 'today');
    assert.equal(recallKind(2), 'soon');
    assert.equal(recallKind(5), null, 'далеко — не повод');
    assert.equal(recallKind(-3), 'past');
    assert.equal(recallKind(-8), null);
    assert.equal(factTopic('20.12 — Концерт в клубе'), 'концерт в клубе');
    assert.equal(factTopic('день рождения кота 03.01'), 'день рождения кота');
    assert.equal(factTopic('свадьба друга 7 декабря'), 'свадьба друга');
    assert.equal(factTopic('Зовут Тестер'), 'зовут Тестер');
    assert.equal(factTopic('ООО Ромашка'), 'ООО Ромашка', 'аббревиатура с большой буквы остаётся');

    const tea: OwnerFact = { text: 'любит зелёный чай', date: null };
    const trip: OwnerFact = { text: '05.12 — поездка на море', date: '2026-12-05' };
    const gig: OwnerFact = { text: '01.12 — концерт в клубе', date: '2026-12-01' };
    const exam: OwnerFact = { text: '03.12 — экзамен', date: '2026-12-03' };
    const far: OwnerFact = { text: '10.03 — отпуск', date: '2027-03-10' };
    assert.equal(pickRecall([tea, trip, gig, exam], T0, {}, false)?.fact, exam, 'сначала событие сегодня');
    const r = pickRecall([tea, trip, gig], T0, {}, false);
    assert.equal(r?.fact, gig, 'потом прошедшее — «как прошло?»');
    assert.equal(r?.kind, 'past');
    assert.equal(pickRecall([tea, trip, gig], T0, { [r!.key]: T0 }, false)?.fact, trip, 'вспомненное не повторяется — дальше скорое');
    assert.equal(pickRecall([tea, far], T0, {}, false), null, 'без повода и не в тишине — молчит');
    assert.equal(pickRecall([tea], T0, {}, true, () => 0.9), null, 'факт без даты — только иногда');
    const plain = pickRecall([tea], T0, {}, true, () => 0);
    assert.equal(plain?.kind, 'plain');
    assert.equal(pickRecall([tea], T0 + MIN, { [plain!.key]: T0 }, true, () => 0), null, 'недавно вспоминала — не повторяет');
    assert.equal(pickRecall([tea], T0 + PLAIN_REPEAT_MS, { [plain!.key]: T0 }, true, () => 0)?.fact, tea, 'через несколько дней — можно снова');
    assert.equal(pickRecall([], T0, {}, true, () => 0), null);

    // Движок: прошедшее событие вспоминает сам, один раз, без текста факта в localStorage.
    const { e, said, store } = rig({ silenceMinutes: 1000, gapMinutes: 0.1 });
    store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    e.facts = [tea, gig];
    assert.equal(await e.tick(T0 + MIN), true);
    assert.equal(said[0].occasion, 'remember');
    assert.ok(REMEMBER.past.lines.map((l) => l.replaceAll('{fact}', 'концерт в клубе')).includes(said[0].say), said[0].say);
    assert.doesNotMatch(store.getItem(STORE_KEY) ?? '', /концерт|чай/, 'в хранилище только хэши');
    assert.match(store.getItem(STORE_KEY) ?? '', new RegExp(factKey(`past:${gig.date}:${gig.text}`)));
    assert.equal(await e.tick(T0 + 10 * MIN), false, 'тот же факт второй раз не вспоминает');
    assert.equal(said.length, 1);

    // В тишине — иногда факт без даты вместо обычной фразы.
    const quiet = rig({ silenceMinutes: 0.1 });
    quiet.store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    quiet.e.facts = [tea];
    assert.equal(await quiet.e.tick(T0 + MIN), true);
    assert.equal(quiet.said[0].occasion, 'remember');
    assert.ok(REMEMBER.plain.lines.map((l) => l.replaceAll('{fact}', 'любит зелёный чай')).includes(quiet.said[0].say), quiet.said[0].say);

    // Живая реплика получает сам факт и когда событие.
    const live = rig({ live: true, silenceMinutes: 1000 }, { live: () => Promise.resolve({ text: 'Как концерт?', emotion: 'happy' }) });
    live.store.setItem(STORE_KEY, JSON.stringify({ greeted: `${new Date(T0).toDateString()}:day` }));
    live.e.facts = [gig];
    assert.equal(await live.e.tick(T0 + MIN), true);
    assert.deepEqual(live.asked, [{ occasion: 'remember', detail: 'fact about the owner: 01.12 — концерт в клубе; it was 2 day(s) ago' }]);
    assert.equal(live.said[0].say, 'Как концерт?');

    // Воспоминания — не в журнал реплик (личные данные).
    const dock = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'companion/CompanionDock.tsx'), 'utf8');
    assert.match(dock, /cue\.occasion !== 'remember'/);
  }

  // ---------- не в ленту куратора и не будит куратора ----------
  {
    const here = dirname(fileURLToPath(import.meta.url));
    const src = ['companion/initiative.ts', 'companion/useInitiative.ts', 'companion/initiativeLines.ts'].map((f) => readFileSync(join(here, f), 'utf8')).join('\n');
    assert.doesNotMatch(src, /\/api\/claude|sessions\/|\/message/, 'инициатива не шлёт сообщений куратору');
  }

  console.log('companionInitiative.test.ts: ok');
}

void main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
