// Компаньон куратора: теги в ответе, позы и реакции доски (чистые функции, без three.js).
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import type { Approval, DeskEvent } from '../../shared/types.ts';
import {
  BUILTIN_MOTIONS,
  blendPose,
  blinkWeight,
  busyPose,
  envelope,
  envelopeSec,
  FIDGETS,
  fidgetPose,
  idlePose,
  moodPose,
  motionPose,
  nextSaccade,
  talkPose,
  type Pose,
} from './companion/motions.ts';
import { boardReaction, workingFromChats } from './companion/reactions.ts';
import { mergeSayLog, parseCues, sayLines, sayLog, sayMs, sayTime, stripCues, visemes } from './companion/tags.ts';
import { gate, heartFill, motionOpen } from './companion/affection.ts';
import { BUILTIN_BACKGROUNDS, backgroundOf, outfitSource } from './companion/outfits.ts';
import type { CompanionItem } from '../../shared/types.ts';

const rsDir = join(dirname(fileURLToPath(import.meta.url)), '../../../desk-rs/crates/desk-server/src');
const rsList = (file: string, name: string): string[] => {
  const m = new RegExp(`${name}: \\[[^\\]]+\\] = \\[([^\\]]+)\\]`).exec(readFileSync(join(rsDir, file), 'utf8'));
  assert.ok(m, `${name} в ${file}`);
  return m[1].split(',').map((x) => x.trim().replace(/"/g, '')).filter(Boolean);
};

// --- теги ---
{
  const r = parseCues('[happy] Привет, хозяин!\n\n[motion:wave][surprised] Смотри.\nОбычная строка [sad] в середине.');
  assert.equal(r.text, 'Привет, хозяин!\n\nСмотри.\nОбычная строка [sad] в середине.');
  assert.deepEqual(r.cues, [{ emotion: 'happy' }, { motion: 'wave', emotion: 'surprised' }]);
}
// Поворот всем телом `[turn:…]`: прячется из ленты, как остальные теги, и в середине строки, и в потоке.
{
  const r = parseCues('[turn:back][happy] Вот так?\nСмотри [turn:-45]\n- [turn:left] пункт');
  assert.equal(r.text, 'Вот так?\nСмотри\n- пункт');
  assert.deepEqual(r.cues, [{ turn: 'back', emotion: 'happy' }, { turn: '-45' }, { turn: 'left' }]);
  assert.equal(parseCues('[turn:ba', true).text, '', 'недописанный тег прячется');
  assert.equal(parseCues('Готово [turn:ri', true).text, 'Готово');
}
{
  const r = parseCues('- [relaxed] пункт списка\n> [angry] цитата\n1. [motion:nod] номер');
  assert.equal(r.text, '- пункт списка\n> цитата\n1. номер', 'теги после маркера списка и цитаты тоже');
  assert.deepEqual(r.cues, [{ emotion: 'relaxed' }, { emotion: 'angry' }, { motion: 'nod' }]);
}
{
  const code = '```\n[happy] это код\n```\n[sad] а это нет';
  const r = parseCues(code);
  assert.equal(r.text, '```\n[happy] это код\n```\nа это нет', 'в блоке кода не трогаем');
  assert.deepEqual(r.cues, [{ emotion: 'sad' }]);
}
{
  assert.equal(stripCues('[link](http://x) и [x]'), '[link](http://x) и [x]', 'ссылки и чужие скобки целы');
  assert.equal(stripCues('[HAPPY] громко'), 'громко');
  assert.equal(stripCues('Текст\n[hap', true), 'Текст\n', 'недопечатанный тег в потоке спрятан');
  assert.equal(stripCues('Текст\n[hap', false), 'Текст\n[hap', 'готовый текст не режем');
}
{
  const v = visemes('[happy] Мама ушла');
  assert.deepEqual(v.filter(Boolean), ['aa', 'aa', 'ou', 'aa'], 'гласные → виземы, теги не произносятся');
  assert.ok(v.includes(null), 'согласные — пауза');
}

// --- реплики аватара [say: …] ---
{
  const r = parseCues('[say: Мур, хозяин!][happy] Итоги задачи\nДеловой текст.\n[say: Ещё [нет] скобок]\nКонец [say: Пока!]');
  assert.equal(r.text, 'Итоги задачи\nДеловой текст.\n[say: Ещё [нет] скобок]\nКонец', 'реплика вырезана; со скобками внутри — не тег');
  assert.deepEqual(r.cues, [{ say: 'Мур, хозяин!', emotion: 'happy' }, { say: 'Пока!' }]);
  assert.equal(parseCues('[SAY: Громко]').cues[0].say, 'Громко', 'регистр текста реплики сохранён');
  assert.deepEqual(parseCues('[say: раз] [say: два]').cues, [{ say: 'раз два' }], 'две реплики в строке — одна фраза');
  assert.equal(stripCues('Текст\n[say: недопеча', true), 'Текст\n', 'недописанная реплика в потоке спрятана');
  assert.equal(stripCues('Текст [say: недопеча', true), 'Текст', 'и в конце строки');
  assert.equal(stripCues('```\n[say: код]\n```'), '```\n[say: код]\n```', 'в коде — как есть');
  assert.deepEqual(sayLines('[say: а]\nтекст\n[say: б]'), ['а', 'б']);
  const items = [
    { kind: 'user', id: 'u', ts: '2026-12-03T10:00:00Z', text: '[say: не моя]' },
    { kind: 'assistant', id: 'a1', ts: '2026-12-03T10:01:00Z', text: '[say: раз]\nДело\n[say: два]', streaming: false },
    { kind: 'assistant', id: 'a2', ts: '2026-12-03T10:02:00Z', text: '[say: печатаю', streaming: true },
  ];
  const log = sayLog(items);
  assert.deepEqual(log.map((e) => [e.id, e.text]), [['a1:0', 'раз'], ['a1:1', 'два']], 'только готовые ответы куратора');
  const merged = mergeSayLog([{ id: 'old:0', ts: '', text: 'старая' }, log[0]], log);
  assert.deepEqual(merged.map((e) => e.id), ['old:0', 'a1:0', 'a1:1'], 'без повторов, старые сохранены');
  assert.equal(mergeSayLog(merged, [], 2).length, 2, 'журнал ограничен');
  assert.equal(sayMs('коротко'), 3420);
  assert.equal(sayMs('я'.repeat(1000)), 14000);
  const now = new Date(2026, 11, 3, 18, 0);
  assert.equal(sayTime(new Date(2026, 11, 3, 9, 5).toISOString(), now), '09:05');
  assert.equal(sayTime(new Date(2026, 11, 1, 23, 59).toISOString(), now), '01.12 23:59');
  assert.equal(sayTime('мусор', now), '');
}

// --- позы ---
{
  const finite = (pose: Pose, what: string) => {
    for (const e of Object.values(pose.bones)) for (const x of e ?? []) assert.ok(Number.isFinite(x) && Math.abs(x) < 3.2, what);
    assert.ok(Number.isFinite(pose.lift ?? 0) && Math.abs(pose.lift ?? 0) < 0.6, `${what}: lift`);
    for (const w of Object.values(pose.face ?? {})) assert.ok(w >= 0 && w <= 1, `${what}: face`);
  };
  for (const m of BUILTIN_MOTIONS) {
    for (const p of [0, 0.25, 0.5, 0.75, 0.99]) finite(motionPose(m, p, p * 7), `${m} ${p}`);
  }
  // Села: ноги согнуты, бёдра опущены.
  const sit = motionPose('sit', 0.5, 3);
  assert.ok(sit.bones.leftUpperLeg![0] < -1 && sit.bones.leftLowerLeg![0] > 1 && (sit.lift ?? 0) < -0.3, 'sit — ноги и бёдра');
  assert.equal(envelopeSec(0, 90), 0);
  assert.equal(envelopeSec(30, 90), 1, 'удержание — полный вес');
  assert.ok(envelopeSec(0.3, 90) > 0 && envelopeSec(0.3, 90) < 1, 'плавно садится');
  // Прыжок: сначала присед, в середине — в воздухе.
  assert.ok((motionPose('jump', 0.15).lift ?? 0) < 0 && (motionPose('jump', 0.5).lift ?? 0) > 0.2, 'jump — присед и полёт');
  // Кружение кончается лицом к зрителю (не раскручивается назад).
  assert.ok(Math.abs(motionPose('spin', 0.95).bones.hips![1]) < 1e-6, 'spin — полный оборот');
  assert.ok((motionPose('wink', 0.45).face?.blinkLeft ?? 0) > 0.9, 'wink — один глаз');
  assert.ok((motionPose('sleep', 0.5, 2).face?.blink ?? 0) === 1, 'sleep — глаза закрыты');
  // Смелые движения (просьба владельца 03.12): позы читаются, а не «чуть шевельнулась».
  assert.ok(motionPose('arch', 0.5).bones.leftUpperArm![2] > 1 && (motionPose('arch', 0.5).face?.blink ?? 0) > 0.8, 'arch — руки вверх, глаза закрыты');
  assert.ok(motionPose('lean', 0.5).bones.hips![0] > 0.3 && motionPose('lean', 0.5).bones.leftUpperLeg![0] < -0.3, 'lean — наклон в бёдрах, ноги прямо');
  assert.ok(Math.abs(motionPose('glance', 0.5).bones.hips![1]) > 0.9, 'glance — отвернулась');
  assert.ok((motionPose('pounce', 0.5).lift ?? 0) > 0.15, 'pounce — в прыжке');
  assert.ok(motionPose('paws', 0.5).bones.rightLowerArm![1] > 1.5, 'paws — лапки у лица');
  // Соблазнительные позы (просьба владельца 05.12): на полу опускаются, спиной — away.
  for (const m of ['lounge', 'kneel', 'recline', 'prone', 'prowl'] as const) {
    assert.ok((motionPose(m, 0.5, 2).sink ?? 0) > 0.4, `${m} — на полу или сидит`);
  }
  for (const m of ['lookback', 'hippop', 'bend', 'wiggle'] as const) assert.equal(motionPose(m, 0.5).away, 1, `${m} — спиной`);
  assert.ok(motionPose('prone', 0.5, 1).bones.hips![0] > 1.3, 'prone — легла на живот');
  assert.ok(Math.abs(motionPose('recline', 0.5, 1).bones.hips![2]) > 1.3, 'recline — на боку');
  assert.ok(Math.abs(motionPose('twirl', 0.99).bones.hips![1]) < 1e-6, 'twirl — полный оборот');
  const still = blendPose(idlePose(1), motionPose('kneel', 0.5, 1), 0.5);
  assert.ok(Math.abs((still.sink ?? 0) - (motionPose('kneel', 0.5, 1).sink ?? 0) / 2) < 1e-9, 'sink смешивается');
  assert.equal(blendPose(motionPose('bend', 0.5), idlePose(1), 1).away, 0, 'away уходит при смене позы');
  for (const m of BUILTIN_MOTIONS) {
    const s = motionPose(m, 0.5, 2);
    assert.ok((s.sink ?? 0) >= 0 && (s.sink ?? 0) < 0.95 && (s.away ?? 0) >= 0 && (s.away ?? 0) <= 1, `${m}: sink, away`);
  }
  for (const f of FIDGETS) for (const p of [0.1, 0.5, 0.9]) finite(fidgetPose(f, p), `${f} ${p}`);
  for (const mood of ['sad', 'happy', 'angry', 'surprised']) finite(moodPose(mood, 1.3)!, mood);
  assert.equal(moodPose('neutral', 1), null);
  assert.ok(moodPose('sad', 0)!.bones.head![0] > 0.15, 'грусть — голова опущена');
  finite(talkPose(2.2), 'talk');
  // «Занята»: варианты сменяются (печатает → ждёт со скрещёнными руками).
  assert.notDeepEqual(busyPose(5).bones.leftLowerArm, busyPose(23).bones.leftLowerArm, 'варианты «занята» разные');
  for (let i = 0; i < 20; i++) {
    const s = nextSaccade(i / 20, (i * 7) % 20 / 20, ((i * 13) % 20) / 20);
    assert.ok(s.hold > 0.3 && Math.abs(s.x) < 0.8 && Math.abs(s.y) < 0.2, 'саккада в разумных пределах');
  }
  assert.ok(nextSaccade(0.2, 0.5, 0.05).away && !nextSaccade(0.2, 0.5, 0.5).away, 'изредка — взгляд в сторону');
  assert.deepEqual(blendPose({ bones: {}, face: { aa: 1 } }, { bones: {}, face: { ou: 1 } }, 0.5).face, { aa: 0.5, ou: 0.5 }, 'лицо тоже смешивается');
  assert.equal(envelope(0), 0);
  assert.equal(envelope(1), 0);
  assert.equal(envelope(0.5), 1);
  assert.ok(envelope(0.05) > 0 && envelope(0.05) < 1, 'плавный вход');
  const idle = idlePose(1);
  assert.deepEqual(blendPose(idle, motionPose('nod', 0.3), 0).bones.head, idle.bones.head, 'вес 0 — покой');
  const half = blendPose({ bones: { head: [0, 0, 0] } }, { bones: { head: [1, 0, 0] } }, 0.5);
  assert.deepEqual(half.bones.head, [0.5, 0, 0]);
  assert.ok(idle.bones.leftUpperArm![2] < -1 && idle.bones.rightUpperArm![2] > 1, 'в покое руки опущены (не T-поза)');
  assert.notDeepEqual(idlePose(1, true).bones.leftLowerArm, idle.bones.leftLowerArm, '«занята» — другая поза');
  assert.notDeepEqual(idlePose(0).bones.chest, idlePose(0.9).bones.chest, 'дышит');
  assert.ok(blinkWeight(0.075) > 0.9, 'середина моргания — глаза закрыты');
  assert.equal(blinkWeight(0.3), 0);
}

// --- встроенные движения совпадают с сервером (правило в промпте) ---
{
  assert.deepEqual(rsList('companion.rs', 'BUILTIN_MOTIONS'), [...BUILTIN_MOTIONS]);
}

// --- реакции доски ---
{
  const pulse = (kind: 'working' | 'idle' | 'failed' | 'done', task = 't1', project = 'p'): DeskEvent => ({ type: 'board-pulse', project, task, number: 7, title: 'Задача', kind });
  let w = new Set<string>();
  let r = boardReaction(pulse('working'), 'p', w);
  assert.deepEqual([...r.working], ['t1']);
  assert.equal(r.reaction?.say, 'Взялась за #7');
  w = r.working;
  r = boardReaction(pulse('working', 't2'), 'p', w);
  assert.equal(r.reaction, null, 'вторая задача — уже занята, без повторной реплики');
  w = r.working;
  r = boardReaction(pulse('done'), 'p', w);
  assert.deepEqual(r.reaction, { emotion: 'happy', motion: 'tummy', say: '#7 влита — ням, наелась!' });
  assert.deepEqual([...r.working], ['t2']);
  r = boardReaction(pulse('failed', 't2'), 'p', r.working);
  assert.equal(r.reaction?.emotion, 'sad');
  assert.equal(r.reaction?.motion, 'facepalm', 'ошибка — фейспалм');
  assert.equal(r.working.size, 0);
  assert.equal(boardReaction(pulse('done', 't1', 'other'), 'p', new Set()).reaction, null, 'чужой проект — тихо');
  assert.equal(boardReaction(pulse('idle'), 'p', new Set(['t1'])).working.size, 0);

  const approval = (over: Partial<Approval>): DeskEvent => ({
    type: 'approval-new',
    approval: { id: 'a', sessionId: 's', sessionTitle: '', projectId: 'p', projectName: 'P', taskKey: '#7', toolName: 'Bash', kind: 'tool', summary: '', url: '', createdAt: '', state: 'pending', by: null, decidedAt: null, ...over },
  });
  assert.deepEqual(boardReaction(approval({}), 'p', new Set()).reaction, { emotion: 'surprised', motion: 'wave', say: 'Задача #7 ждёт разрешения' });
  assert.deepEqual(boardReaction(approval({ kind: 'question' }), 'p', new Set()).reaction, { emotion: 'surprised', motion: 'think', say: 'Задача #7 спрашивает' }, 'вопрос — задумалась');
  assert.equal(boardReaction(approval({ projectId: 'q' }), 'p', new Set()).reaction, null);
  assert.equal(boardReaction({ type: 'sessions-changed' }, 'p', new Set()).reaction, null);
  assert.deepEqual([...workingFromChats([{ id: 'a', working: true }, { id: 'b', working: false }])], ['a']);
}

// --- наряд, фон, симпатия в тегах: прячутся из ленты ---
{
  const r = parseCues('[happy][outfit:sakura] Переоделась!\n[motion:dance][bg:night] Смотри.\nСпасибо, хозяин. [affection:+3]\n[affection:-2]');
  assert.equal(r.text, 'Переоделась!\nСмотри.\nСпасибо, хозяин.\n');
  assert.deepEqual(r.cues, [{ emotion: 'happy' }, { motion: 'dance' }]);
  assert.equal(stripCues('Хорошо сказано [happy]'), 'Хорошо сказано', 'тег в конце строки тоже');
  assert.equal(stripCues('в середине [affection:+3] не трогаем'), 'в середине [affection:+3] не трогаем');
  assert.equal(stripCues('```\n[affection:+3]\n```'), '```\n[affection:+3]\n```', 'в коде — как есть');
  assert.equal(stripCues('Спасибо! [affec', true), 'Спасибо!', 'недопечатанный тег в конце строки спрятан');
}

// --- симпатия: пороги как на сервере, отказ ---
{
  const rs = readFileSync(join(rsDir, 'companion/affection.rs'), 'utf8');
  const levels: Record<string, number> = {};
  for (const m of rs.matchAll(/\("([a-z]+)", (\d+)\)/g)) levels[m[1]] = Number(m[2]);
  for (const name of BUILTIN_MOTIONS) assert.ok(name in levels, `порог для ${name}`);
  assert.ok(!motionOpen('dance', 59, levels) && motionOpen('dance', 60, levels), 'танец с 60');
  assert.ok(motionOpen('greeting', 0, levels), 'загруженное — сразу');
  assert.deepEqual(gate({ motion: 'dance', emotion: 'happy', fromTag: true }, 40, levels), { motion: 'shake', emotion: 'sad', fromTag: true, say: '«dance» — с 60 ❤' }, 'тег куратора — отказ');
  assert.deepEqual(gate({ motion: 'cheer', emotion: 'happy', say: '#7 влита!' }, 10, levels), { emotion: 'happy', say: '#7 влита!' }, 'реакция доски — без закрытого движения');
  assert.deepEqual(gate({ motion: 'dance', fromTag: true }, 75, levels), { motion: 'dance', fromTag: true });
  assert.equal(heartFill(64), 0.64);
  assert.equal(heartFill(150), 1);
  assert.equal(heartFill(-3), 0);
}

// --- наряды и фоны ---
{
  assert.deepEqual([...BUILTIN_BACKGROUNDS], rsList('companion/wardrobe.rs', 'BUILTIN_BACKGROUNDS'));
  // Встроенной модели нет: без загруженных нарядов модели нет вовсе.
  assert.equal(outfitSource({ outfit: null, outfits: [] }), null);
  assert.equal(outfitSource({ outfit: 'default', outfits: [] }), null, 'прежний встроенный наряд — тоже нет');
  const outfits: CompanionItem[] = [
    { name: 'custom', kind: 'custom', size: 10, label: 'me.vrm' },
    { name: 'summer', kind: 'uploaded', size: 20 },
  ];
  assert.deepEqual(outfitSource({ outfit: 'custom', outfits }), { url: '/api/companion/model?v=custom%3A10', key: 'custom:custom%3A10' });
  assert.match(outfitSource({ outfit: 'summer', outfits })!.url, /^\/api\/companion\/outfits\/summer\?v=/);
  assert.equal(outfitSource({ outfit: 'gone', outfits })!.key, 'custom:custom%3A10', 'нет наряда — первая доступная модель');
  assert.equal(outfitSource({ outfit: 'gone', outfits: outfits.slice(1) })!.key, 'uploaded:summer%3A20');
  // Файлы моделей в веб-сборку не попадают: в public их нет.
  const publicDir = join(dirname(fileURLToPath(import.meta.url)), '../public');
  const models = (readdirSync(publicDir, { recursive: true }) as string[]).filter((f) => /\.(vrm|vrma|glb|fbx|pmx)$/i.test(f));
  assert.deepEqual(models, [], 'в web/public нет файлов моделей');
  const backgrounds: CompanionItem[] = [{ name: 'night', kind: 'builtin' }, { name: 'room', kind: 'uploaded', size: 5 }];
  assert.deepEqual(backgroundOf({ background: 'night', backgrounds }), { className: 'companion-bg-night' });
  assert.deepEqual(backgroundOf({ background: 'room', backgrounds }), { className: 'companion-bg-image', image: '/api/companion/backgrounds/room?v=5' });
  const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'companion/Companion.css'), 'utf8');
  for (const b of BUILTIN_BACKGROUNDS.filter((x) => x !== 'default')) assert.ok(css.includes(`.companion-bg-${b}`), `фон ${b} в CSS`);
}

console.log('companion: ok');
