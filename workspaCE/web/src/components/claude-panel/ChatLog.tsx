import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { ChatItem, PermissionAnswer } from '../../../../shared/types.ts';
import { ChatItemView, DaySeparator, SubagentCard, ToolGroup, TypingDots, type QueueAction, type UserAction } from '../ChatItems.tsx';
import { withDaySeparators } from '../../chatTime.ts';
import { groupChat } from '../../toolBrief.ts';
import { windowWithSubagents } from '../../subagents.ts';
import { t, useLang } from '../../i18n/index.ts';
import { Icon } from '../Icon.tsx';
import { useAgentName } from '../../agent.ts';
import { type TurnSpend } from '../../turnSpend.ts';
import { HEAD_SHOWN, headStep, type HeadScroll, type HeadState } from '../../chatHead.ts';
import { anchorShift } from '../../chatAnchor.ts';
import { NARROW, setReadingMode } from './layout.ts';
import { quietService } from '../../chatService.ts';
import { useAppendEnter } from '../../fx.ts';

/**
 * Сколько последних элементов ленты рисовать сразу; выше — дорисовываются при прокрутке вверх
 * (и сразу после первого кадра, если хвост не заполнил экран). Каждый элемент — markdown и вёрстка:
 * в WebKitGTK 40 элементов вместо 20 — это +40–60 мс к открытию чата.
 */
const CHAT_WINDOW = 20;
/** Ближе к низу (пикселей), прокручивая вниз, — лента снова приклеивается к низу. */
const STICK_PX = 80;
/** По сколько дорисовывать при прокрутке вверх. */
const CHAT_STEP = 80;
/** Инерция после отпускания пальца (и плавная прокрутка колесом) — ещё прокрутка человека, пока события
 *  прокрутки идут чаще этого, мс. */
const FLING_GAP_MS = 200;
/** Лента у самого низа и прокрутка стихла на столько мс — окно обрезается до хвоста. */
const TRIM_IDLE_MS = 400;
export const NO_ITEMS: ChatItem[] = [];

/** Последнее отправленное модели сообщение владельца (не из очереди). */
export function lastOwnMessage(items: ChatItem[]): Extract<ChatItem, { kind: 'user' }> | undefined {
  for (let i = items.length - 1; i >= 0; i--) {
    const it = items[i];
    if (it.kind === 'user' && !it.queued) return it;
  }
  return undefined;
}

/** Лента под memo: перерисовывается со своими элементами, а не с каждым рендером панели. */
export const ChatLog = memo(function ChatLog({
  items: all,
  older,
  loadOlder,
  answer,
  running,
  spend,
  queueAction,
  ended,
  verboseTools,
  userAction,
  userBlock = null,
}: {
  queueAction: QueueAction;
  /** «Изменить» и «Удалить» у последнего сообщения владельца. */
  userAction?: UserAction;
  /** Почему они сейчас недоступны (идёт ход, чат закрыт); null — доступны. */
  userBlock?: string | null;
  ended: boolean;
  /** Прежний вид: каждый вызов инструмента отдельной строкой. */
  verboseTools: boolean;
  items: ChatItem[];
  /** Сколько элементов ещё на сервере раньше items. */
  older: number;
  loadOlder: () => Promise<boolean>;
  answer: (id: string, a: PermissionAnswer) => Promise<void>;
  running: boolean;
  spend: Map<string, TurnSpend>;
}) {
  useLang();
  const agent = useAgentName();
  // Без шума сжатия контекста и пустых «Готово» служебных ходов.
  const items = useMemo(() => quietService(all), [all]);
  const box = useRef<HTMLDivElement>(null);
  // «Приклеена к низу»: решает только прокрутка самого человека (см. onScroll и обработчики жестов).
  // Пока приклеена — новые элементы и стрим держат ленту внизу; отлип — лента не двигается ничем.
  const stick = useRef(true);
  // scrollTop после последней прокрутки (своей или нашей): направление жеста человека.
  const lastTop = useRef(0);
  const touchY = useRef<number | null>(null);
  // Внизу появилось новое, а лента отлипла — кнопка «↓ Новые сообщения».
  const [unseen, setUnseen] = useState(false);
  const lastId = useRef(items[items.length - 1]?.id);
  // С какого элемента рисуется лента. null — хвост из CHAT_WINDOW последних (окно едет за новыми,
  // это видно только внизу). Отлипла или дорисовали старое — начало закреплено по id: новые элементы
  // внизу и догрузка старого с сервера не сдвигают то, что человек сейчас читает.
  const [fromId, setFromId] = useState<string | null>(null);
  // Первые видимые сообщения перед дорисовкой старого сверху (и прокрутка в тот момент): после неё первое
  // уцелевшее из них остаётся на том же месте экрана (chatAnchor.ts). Несколько — верхний элемент окна сам
  // может пересоздаться при дорисовке (группа инструментов или разделитель дня сливаются с дорисованными
  // над ними).
  const anchor = useRef<{ nodes: { node: Element; top: number }[]; scrollTop: number; scrollHeight: number } | null>(null);
  // Править и удалять можно только последнее отправленное сообщение владельца (очередь — своими кнопками).
  const lastUserId = useMemo(() => lastOwnMessage(items)?.id ?? null, [items]);
  const tail = Math.max(0, items.length - CHAT_WINDOW);
  const fromAt = fromId ? items.findIndex((i) => i.id === fromId) : -1;
  const hidden = fromAt >= 0 ? Math.min(fromAt, tail) : tail;
  // Субагент, начатый до окна, — целиком (карточка со всей лентой), а не обрывком.
  const units = useMemo(
    () => withDaySeparators(groupChat(hidden ? windowWithSubagents(items, hidden) : items, verboseTools)),
    [items, hidden, verboseTools],
  );

  // Новое сообщение въезжает снизу — только дописанное после первой отрисовки (не история, не догрузка сверху);
  // лента пересоздаётся на каждую сессию (key у ChatLog), поэтому область одна.
  useAppendEnter(box, 0);

  const captureAnchor = () => {
    const el = box.current;
    if (!el) return;
    const top = el.getBoundingClientRect().top;
    const found: { node: Element; top: number }[] = [];
    for (const child of el.children) {
      // «Показать раньше» всегда первая и после дорисовки на том же месте — не якорь.
      if (child.classList.contains('chat-more')) continue;
      const r = child.getBoundingClientRect();
      if (r.bottom > top) found.push({ node: child, top: r.top });
      if (found.length >= 4) break;
    }
    anchor.current = { nodes: found, scrollTop: el.scrollTop, scrollHeight: el.scrollHeight };
  };

  // Телефон (узкий экран): человек листает ленту в любую сторону — шапка чата уезжает (класс .reading
  // у .claude, только CSS узкого экрана), лента у самого низа или короче экрана — шапка на месте (правило —
  // headStep в chatHead.ts). Прокрутка человека — палец с инерцией, колесо и клавиши (и плавная прокрутка
  // после них); прокрутки самой ленты (низ, якорь при дорисовке старого, отступ под шапку) не прячут.
  // На широком экране шапку не трогаем. Класс ставится прямо в DOM: перерисовка всей панели на каждый
  // поворот прокрутки не нужна.
  const touching = useRef(false);
  const trimTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => { if (trimTimer.current) clearTimeout(trimTimer.current); }, []);
  // Обрезка окна до хвоста — после того, как человек у самого низа перестал листать (прокрутка, колесо, клавиши):
  // смена раскладки на тысячи px посреди плавной прокрутки отбрасывала ленту от низа.
  const armTrim = () => {
    if (trimTimer.current) clearTimeout(trimTimer.current);
    trimTimer.current = setTimeout(() => {
      trimTimer.current = null;
      const c = box.current;
      if (c && stick.current && c.scrollHeight - c.scrollTop - c.clientHeight <= 2) setFromId(null);
    }, TRIM_IDLE_MS);
  };
  const userUntil = useRef(0);
  const head = useRef<HeadState>(HEAD_SHOWN);
  const headUpdate = (e: HeadScroll) => {
    const root = box.current?.closest('.claude');
    // Фокус поля ввода (или нажатие на шапку) снял .reading снаружи — состояние догоняет DOM.
    if (head.current.hidden && NARROW.matches && root && !root.classList.contains('reading')) head.current = HEAD_SHOWN;
    const next = headStep(head.current, e);
    if (next === head.current) return;
    head.current = next;
    if (next.hidden && !NARROW.matches) return;
    setReadingMode(root, next.hidden);
  };
  // Лента сама у низа или прокручивать нечего — шапка на месте (открытие чата, новое внизу, отступ под шапку).
  const headAtRest = () => {
    const el = box.current;
    if (el) headUpdate({ d: 0, dist: el.scrollHeight - el.scrollTop - el.clientHeight, room: el.scrollHeight - el.clientHeight, byUser: false });
  };
  const userInput = () => {
    userUntil.current = performance.now() + FLING_GAP_MS;
  };
  // Открыли или сменили чат (лента — новый экземпляр) — шапка на месте; ушли — тоже.
  useEffect(() => {
    const root = box.current?.closest('.claude');
    root?.classList.remove('reading');
    return () => root?.classList.remove('reading');
  }, []);

  const unstick = () => {
    if (!stick.current) return;
    stick.current = false;
    if (fromId === null && items[hidden]) setFromId(items[hidden].id);
  };

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const a = anchor.current;
    anchor.current = null;
    if (stick.current) el.scrollTop = el.scrollHeight;
    else if (a) {
      const marks = a.nodes.map((c) => ({ top: c.top, now: c.node.isConnected ? c.node.getBoundingClientRect().top : null }));
      const shift = anchorShift({ marks, scrollTop: a.scrollTop, scrollHeight: a.scrollHeight }, el.scrollTop, el.scrollHeight);
      if (Math.abs(shift) >= 0.5) el.scrollTop += shift;
    }
    lastTop.current = el.scrollTop;
    // Автопрокрутка к новому внизу (или лента короче экрана) — шапка не остаётся спрятанной.
    headAtRest();
    // Новое внизу (не дорисовка старого сверху и не дельта стрима), а лента отлипла — показать кнопку.
    const id = items[items.length - 1]?.id;
    if (id !== lastId.current) {
      lastId.current = id;
      if (!stick.current && id) setUnseen(true);
    }
  }, [items, hidden]);

  const loading = useRef(false);
  const failedFor = useRef<string | null>(null);
  const revealMore = () => {
    if (!hidden) return;
    captureAnchor();
    setFromId(items[Math.max(0, hidden - CHAT_STEP)].id);
  };
  // Старое догружено с сервера (сменился первый элемент) — дорисовать его порцию над видимым.
  const wantMore = useRef(false);
  useEffect(() => {
    if (wantMore.current && hidden) {
      wantMore.current = false;
      revealMore();
    }
  }, [items[0]?.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const showMore = () => {
    if (!box.current || loading.current) return;
    if (hidden) {
      revealMore();
      return;
    }
    // Всё, что было в памяти, уже нарисовано — догружаем старое с сервера (не повторяя неудачный запрос).
    const first = items[0]?.id ?? null;
    if (older <= 0 || first === failedFor.current) return;
    loading.current = true;
    wantMore.current = true;
    void loadOlder().then((got) => {
      loading.current = false;
      if (!got) {
        failedFor.current = first;
        wantMore.current = false;
      }
    });
  };

  // Хвост короче экрана — прокрутки нет, onScroll не придёт: дорисовываем выше после кадра.
  useEffect(() => {
    const el = box.current;
    if (el && anchor.current === null && (hidden || older > 0) && el.scrollHeight < el.clientHeight + 300) showMore();
  });

  const toBottom = () => {
    const el = box.current;
    stick.current = true;
    setUnseen(false);
    setFromId(null);
    if (el) {
      el.scrollTop = el.scrollHeight;
      lastTop.current = el.scrollTop;
    }
    headAtRest();
  };

  return (
    <div className="chat-wrap">
    <div
      className="chat"
      ref={box}
      onWheel={(e) => {
        userInput();
        if (trimTimer.current) armTrim();
        if (e.deltaY < 0) unstick();
      }}
      onPointerDown={(e) => {
        // Мышь на полосе прокрутки: перетаскивание — тоже прокрутка человека.
        if (e.pointerType !== 'touch') userInput();
      }}
      onTouchStart={(e) => {
        touching.current = true;
        touchY.current = e.touches[0]?.clientY ?? null;
      }}
      onTouchEnd={(e) => {
        if (e.touches.length) return;
        touching.current = false;
        userInput();
      }}
      onTouchCancel={() => {
        touching.current = false;
        userInput();
      }}
      onTouchMove={(e) => {
        const y = e.touches[0]?.clientY;
        // Палец идёт вниз — лента прокручивается вверх, к старому.
        if (y !== undefined && touchY.current !== null && y > touchY.current + 2) unstick();
        if (y !== undefined) touchY.current = y;
      }}
      onKeyDown={(e) => {
        userInput();
        if (trimTimer.current) armTrim();
        if (['ArrowUp', 'PageUp', 'Home'].includes(e.key) || (e.key === ' ' && e.shiftKey)) unstick();
      }}
      onScroll={(e) => {
        const el = e.currentTarget;
        const top = el.scrollTop;
        const dist = el.scrollHeight - top - el.clientHeight;
        // Наша прокрутка уже записана в lastTop: двигал ленту человек, только если top с ней не совпал.
        const d = top - lastTop.current;
        const byUser = Math.abs(d) > 1;
        if (dist <= 2) stick.current = true;
        else if (d < -1) unstick();
        else if (d > 1 && dist < STICK_PX) stick.current = true;
        lastTop.current = top;
        // Человек: палец, колесо, клавиши, полоса прокрутки — и инерция или плавная прокрутка после них
        // (события прокрутки ещё идут). Отскок iOS у верха (top < 0) не считаем.
        let human = false;
        if (byUser) {
          const now = performance.now();
          human = touching.current || now < userUntil.current;
          if (human && !touching.current) userUntil.current = now + FLING_GAP_MS;
        }
        headUpdate({ d, dist, room: el.scrollHeight - el.clientHeight, byUser: human && top > 0 });
        if (stick.current) {
          if (unseen) setUnseen(false);
          // Человек вернулся к самому низу — снова держим только хвост ленты. Не раньше: обрезка окна
          // прокручивает в конец, и последние до STICK_PX px лента проскакивала бы рывком.
          if (trimTimer.current) {
            clearTimeout(trimTimer.current);
            trimTimer.current = null;
          }
          if (byUser && fromId !== null && dist <= 2) armTrim();
        } else if (trimTimer.current) {
          clearTimeout(trimTimer.current);
          trimTimer.current = null;
        }
        if (top < 300 && (hidden || older > 0) && anchor.current === null) showMore();
      }}
    >
      {items.length === 0 && <div className="empty-small">{t('chat.log.empty', { agent })}</div>}
      {hidden + older > 0 && (
        <button
          className="btn ghost small chat-more"
          onClick={showMore}
        >
          {t('chat.log.showEarlier', { n: hidden + older })}
        </button>
      )}
      {units.map((unit) => {
        if (unit.kind === 'day')
          return (
            <DaySeparator
              key={unit.id}
              label={unit.label}
              ts={unit.ts}
            />
          );
        if (unit.kind === 'tools')
          return (
            <ToolGroup
              key={unit.id}
              unit={unit}
              answer={answer}
            />
          );
        if (unit.kind === 'subagent')
          return (
            <SubagentCard
              key={unit.id}
              unit={unit}
              answer={answer}
            />
          );
        const item = unit.item;
        return (
        <ChatItemView
          key={item.id}
          item={item}
          answer={answer}
          spend={item.kind === 'result' ? spend.get(item.id) : undefined}
          queueAction={item.kind === 'user' && item.queued ? queueAction : undefined}
          ended={ended}
          userAction={item.id === lastUserId ? userAction : undefined}
          userBlock={item.id === lastUserId ? userBlock : undefined}
        />
        );
      })}
      {running && !items.some((i) => i.kind === 'assistant' && i.streaming) && (
        <div
          className="working"
          data-fx="off"
        >
          <TypingDots /> {t('chat.log.working', { agent })}
        </div>
      )}
    </div>
      {unseen && (
        <button
          className="btn small chat-new"
          onClick={toBottom}
        >
          <Icon name="chevronDown" /> {t('chat.log.newMessages')}
        </button>
      )}
    </div>
  );
});
