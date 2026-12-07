// Фразы, эмоции и движения на касания аватара — правьте здесь. Ключ — зона и жест (`tap` — клик,
// `stroke` — поглаживание); интимные зоны (`chest`, `butt`, `thigh`, `private` — пах) — одна фраза на
// оба жеста; `enough` — слишком часто подряд. `low` —
// симпатия ниже `TOUCH_WARM`, `high` — от неё. Движения — по порядку: играет первое открытое по
// симпатии (закрытые пропускаются), нет открытых — только эмоция и фраза. Фраза не повторяется
// подряд (`touch.ts`).

import type { Emotion } from './tags.ts';

/** С какой симпатии касания встречают тепло («друзья»). */
export const TOUCH_WARM = 40;

export interface TouchBeat {
  emotion: Emotion;
  motions: readonly string[];
  lines: readonly string[];
}

/** Зоны с фразой на каждый жест (остальные — `INTIMATE` в `touch.ts`: одна фраза). */
export const GESTURE_ZONES = ['head', 'face', 'lips', 'neck', 'nape', 'shoulder', 'back', 'arm', 'hand', 'belly', 'lowerBack', 'leg'] as const;

export type TouchLineKey = `${(typeof GESTURE_ZONES)[number]}.${'tap' | 'stroke'}` | 'chest' | 'butt' | 'thigh' | 'private' | 'enough';

export const TOUCH_LINES: Record<TouchLineKey, { low: TouchBeat; high: TouchBeat }> = {
  'head.tap': {
    low: { emotion: 'surprised', motions: ['think', 'nod'], lines: ['М? Что такое?', 'Тук-тук — кто там?', 'Я вообще-то работаю.'] },
    high: { emotion: 'happy', motions: ['wink', 'nod'], lines: ['Хи, ты чего?', 'Да-да, я здесь!', 'Привет-привет!'] },
  },
  'head.stroke': {
    low: { emotion: 'relaxed', motions: ['nod'], lines: ['Ну… ладно, можно.', 'Причёску не помни.', 'Хм. Неплохо.'] },
    high: { emotion: 'relaxed', motions: ['dreamy', 'paws', 'nod'], lines: ['Мррр… ещё!', 'Вот так — самое то.', 'Гладь, не останавливайся~'] },
  },
  'face.tap': {
    low: { emotion: 'angry', motions: ['shake'], lines: ['Эй, не трогай лицо!', 'По щекам — не надо.', 'Аккуратнее!'] },
    high: { emotion: 'surprised', motions: ['shy', 'hairflip', 'nod'], lines: ['Ой! Щёки не резиновые.', 'Пип! Нос — не кнопка.', 'Ты меня дразнишь?'] },
  },
  'face.stroke': {
    low: { emotion: 'surprised', motions: ['shrug', 'shake'], lines: ['Это… слишком близко.', 'Мы не настолько знакомы.', 'Руку убери, пожалуйста.'] },
    high: { emotion: 'happy', motions: ['shy', 'dreamy'], lines: ['Тёплая ладонь…', 'Ну вот, теперь краснею.', 'Мне нравится, когда ты так.'] },
  },
  'arm.tap': {
    low: { emotion: 'neutral', motions: ['think'], lines: ['Что? Позвать кого-то?', 'Я слушаю.', 'Да?'] },
    high: { emotion: 'happy', motions: ['wave', 'nod'], lines: ['Пойдём куда-нибудь?', 'Держи краба!', 'Я рядом, не бойся.'] },
  },
  'arm.stroke': {
    low: { emotion: 'neutral', motions: ['shrug'], lines: ['Щекотно.', 'Рукав помнёшь.', 'Ну и зачем?'] },
    high: { emotion: 'relaxed', motions: ['hug', 'sway', 'nod'], lines: ['Можно взять тебя под руку?', 'Мурашки побежали…', 'Приятно, правда.'] },
  },
  'shoulder.tap': {
    low: { emotion: 'surprised', motions: ['glance', 'think'], lines: ['Ой! Напугал.', 'Что случилось?', 'Я тут, тут.'] },
    high: { emotion: 'happy', motions: ['glance', 'wave'], lines: ['А? Я вся внимание!', 'Ты меня звал?', 'Хи, попался!'] },
  },
  'shoulder.stroke': {
    low: { emotion: 'relaxed', motions: ['nod'], lines: ['Плечи и правда затекли.', 'Ладно, разомни.', 'Хм, неплохо.'] },
    high: { emotion: 'relaxed', motions: ['lean', 'sway', 'nod'], lines: ['Ммм, массаж — да!', 'Ещё чуть левее…', 'Можно я на тебя обопрусь?'] },
  },
  'belly.tap': {
    low: { emotion: 'surprised', motions: ['tummy', 'shrug'], lines: ['Ай! Не тычь.', 'Я не кнопка лифта.', 'Эй, это живот!'] },
    high: { emotion: 'happy', motions: ['tummy', 'jump'], lines: ['Хи-хи, щекотно!', 'Животик не трогать — он полный задач!', 'Бип-бип!'] },
  },
  'belly.stroke': {
    low: { emotion: 'angry', motions: ['shake'], lines: ['Так, это уже лишнее.', 'Руки при себе.', 'Мне неуютно.'] },
    high: { emotion: 'surprised', motions: ['shy', 'tummy'], lines: ['Эм… ты смелый сегодня.', 'Ой, щекотно же!', 'Только не при всех…'] },
  },
  'lips.tap': {
    low: { emotion: 'surprised', motions: ['shy', 'shake'], lines: ['Ой! Это… губы.', 'Мм?! Ты чего?', 'Не так сразу…'] },
    high: { emotion: 'happy', motions: ['kiss', 'shy'], lines: ['Чмок — поймала!', 'Это был поцелуй? Ещё!', 'Мм, сладко~'] },
  },
  'lips.stroke': {
    low: { emotion: 'surprised', motions: ['shy', 'shrug'], lines: ['Губы… не надо, я краснею.', 'Мы же только знакомимся.', 'Ой, щекотно губам.'] },
    high: { emotion: 'relaxed', motions: ['kiss', 'dreamy', 'shy'], lines: ['Мм… ещё чуть-чуть.', 'Так нежно… я вся горю.', 'Хочешь поцелуй? Держи~'] },
  },
  'neck.tap': {
    low: { emotion: 'surprised', motions: ['shake', 'shrug'], lines: ['Эй, горло — не трогать!', 'Ай, щекотно под подбородком.', 'Осторожнее с шеей.'] },
    high: { emotion: 'happy', motions: ['shy', 'nod'], lines: ['Хи, там щекотно!', 'Под подбородком — как котёнку?', 'Мрр, ну ты и хитрый.'] },
  },
  'neck.stroke': {
    low: { emotion: 'surprised', motions: ['shake'], lines: ['Шею — не надо, мурашки.', 'Это слишком близко.', 'Ой, не по горлу.'] },
    high: { emotion: 'relaxed', motions: ['dreamy', 'shy'], lines: ['Мрр… под подбородком приятно.', 'Ещё чуть-чуть…', 'Я сейчас замурлычу.'] },
  },
  'nape.tap': {
    low: { emotion: 'surprised', motions: ['glance', 'shake'], lines: ['Ай! Кто там сзади?', 'Не подкрадывайся!', 'Мурашки по спине…'] },
    high: { emotion: 'happy', motions: ['glance', 'shy'], lines: ['Ой! Ты за спиной?', 'Хи, щекотно в затылок!', 'Поймал меня врасплох.'] },
  },
  'nape.stroke': {
    low: { emotion: 'surprised', motions: ['shrug', 'shake'], lines: ['Ух, мурашки до хвоста.', 'Шея сзади — чувствительная!', 'Ну… ладно, но аккуратно.'] },
    high: { emotion: 'relaxed', motions: ['dreamy', 'sway'], lines: ['Ммм, по шее — дрожь до пяток.', 'Ещё… только не останавливайся.', 'Ой, аж передёрнуло — приятно.'] },
  },
  'back.tap': {
    low: { emotion: 'surprised', motions: ['glance', 'think'], lines: ['А? Что за спиной?', 'Ты меня позвал?', 'Ой, напугал.'] },
    high: { emotion: 'happy', motions: ['glance', 'wave'], lines: ['Хи, я тут!', 'По спинке — тук-тук?', 'Обернуться или так постоять?'] },
  },
  'back.stroke': {
    low: { emotion: 'relaxed', motions: ['nod'], lines: ['Спина и правда затекла.', 'Ладно, лопатки можно.', 'Хм… неплохо.'] },
    high: { emotion: 'relaxed', motions: ['sway', 'dreamy', 'lean'], lines: ['Ммм, массаж спинки — да!', 'Между лопатками… вот тут!', 'Я так растаю.'] },
  },
  'lowerBack.tap': {
    low: { emotion: 'surprised', motions: ['shrug', 'glance'], lines: ['Ай! Поясница!', 'Не тычь в спину.', 'Эй, полегче.'] },
    high: { emotion: 'happy', motions: ['glance', 'shy'], lines: ['Хи, щекотно в пояснице!', 'Ты где это трогаешь?', 'Ой, прямо в точку.'] },
  },
  'lowerBack.stroke': {
    low: { emotion: 'relaxed', motions: ['nod', 'shrug'], lines: ['Поясница ноет… ладно, можно.', 'Только не ниже.', 'Хм, помогает.'] },
    high: { emotion: 'relaxed', motions: ['arch', 'sway', 'dreamy'], lines: ['Ммм, прогибаюсь сама…', 'Вот здесь, да — не останавливайся.', 'Поясницу так — лучшее за день.'] },
  },
  'hand.tap': {
    low: { emotion: 'neutral', motions: ['think', 'nod'], lines: ['Да? Что-то нужно?', 'Ладошка — тут.', 'Хм?'] },
    high: { emotion: 'happy', motions: ['wave', 'heart'], lines: ['Дай пять!', 'Держи мою ладошку.', 'Пойдём вместе?'] },
  },
  'hand.stroke': {
    low: { emotion: 'neutral', motions: ['shrug'], lines: ['Пальцы щекотно.', 'Ну… держи, если хочешь.', 'Руку вернёшь?'] },
    high: { emotion: 'relaxed', motions: ['hug', 'heart', 'sway'], lines: ['Держаться за руки — тепло.', 'Не отпускай, ладно?', 'Твоя ладонь тёплая.'] },
  },
  'leg.tap': {
    low: { emotion: 'surprised', motions: ['stomp', 'shrug'], lines: ['Эй, по коленке!', 'Ноги — не барабан.', 'Ай!'] },
    high: { emotion: 'happy', motions: ['jump', 'shy'], lines: ['Хи, щекотно в коленку!', 'Пятки не трогать — я смеюсь!', 'Бип по коленке!'] },
  },
  'leg.stroke': {
    low: { emotion: 'surprised', motions: ['shake'], lines: ['Щекотно же!', 'Ноги — не надо.', 'Ну и зачем?'] },
    high: { emotion: 'happy', motions: ['shy', 'sway'], lines: ['Хи-хи, ступни щекотные!', 'Ой, мурашки по ногам.', 'Ты сегодня ласковый.'] },
  },
  chest: {
    low: { emotion: 'angry', motions: ['shake', 'facepalm', 'stomp'], lines: ['Эй! Это грудь, вообще-то!', 'Руки убрал. Быстро.', 'Мы так не договаривались!'] },
    high: { emotion: 'surprised', motions: ['shy', 'facepalm'], lines: ['Ой… ты куда руку положил?', 'Смущаешь же, нахал…', 'Ну не здесь же…'] },
  },
  butt: {
    low: { emotion: 'angry', motions: ['stomp', 'shake', 'facepalm'], lines: ['Эй! Это что сейчас было?!', 'Руки от попы!', 'Ещё раз — и получишь.'] },
    high: { emotion: 'surprised', motions: ['shy', 'glance'], lines: ['Ай! Ну ты и наглый…', 'Сзади подкрался — и сразу туда?', 'Хи… смущаешь же.'] },
  },
  thigh: {
    low: { emotion: 'angry', motions: ['shake', 'stomp'], lines: ['Бедро — не трогать.', 'Руку выше колена не надо.', 'Это лишнее.'] },
    high: { emotion: 'relaxed', motions: ['shy', 'sway'], lines: ['Ммм… только осторожно.', 'Тёплая рука на бедре… ладно.', 'Ты сегодня смелый.'] },
  },
  private: {
    low: { emotion: 'angry', motions: ['stomp', 'facepalm', 'shake'], lines: ['Ты что себе позволяешь?!', 'Руки! Выше! Сейчас же!', 'Ещё раз — и обижусь всерьёз.'] },
    high: { emotion: 'surprised', motions: ['shy', 'facepalm'], lines: ['Эй! Не туда!', 'Ну ты и нахал…', 'Не здесь же, смущаешь!'] },
  },
  enough: {
    low: { emotion: 'angry', motions: ['stomp', 'shake'], lines: ['Хватит меня тыкать!', 'Всё, отстань.', 'Я сейчас уйду в угол.'] },
    high: { emotion: 'angry', motions: ['facepalm', 'shake'], lines: ['Ну хватит уже!', 'Перерыв! Дай отдышаться.', 'Так часто — уже не мило.'] },
  },
};
