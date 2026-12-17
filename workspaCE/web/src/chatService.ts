import type { ChatItem } from "../../shared/types.ts";
import { clip } from "./toolBrief.ts";

/**
 * Служебное в ленте чата: сообщения панели и агентов модели (не слова владельца) и шум сжатия контекста.
 * Чистые функции: тесты — `chatService.test.ts`.
 */

/** Откуда пришло сообщение, которое в ленте — «от пользователя», но написал не владелец. */
export type ServiceSource = "panel" | "curator" | "mcp";

export interface ServiceMessage {
  from: ServiceSource;
  /** Одна строка для свёрнутого вида. */
  gist: string;
  /** Полный текст без метки источника. */
  body: string;
}

const PREFIXES: [RegExp, ServiceSource][] = [
  [/^\[доска\]\s*/, "panel"], // i18n-ok: server message marker
  [/^\[S\.L\.V\.S\.\]\s*/, "panel"],
  [/^\[панель\]\s*/, "panel"], // i18n-ok: old server marker (итоги панели задачам до метки S.L.V.S.)
  [/^(?=request_secret_file result:)/, "panel"], // старый итог секретного файла куратору — без метки
  [/^\[запасная проверка\]\s*/, "panel"], // i18n-ok: server message marker
  [/^\[куратор\]\s*/, "curator"], // i18n-ok: server message marker
  [/^\[MCP\]\s*/, "mcp"],
  // Действия панели в ленте: «▶ Фаза Running», «▶ продолжаю после перезапуска», «↻ Продолжаю сам…», «⏰ будильник: …».
  [/^[▶↻⏰]\s*/, "panel"],
];

/** Сообщение панели (события доски, будильники, продолжение плана), куратора (в чате задачи) или MCP; null — написал владелец. */
export function serviceMessage(text: string): ServiceMessage | null {
  for (const [re, from] of PREFIXES) {
    const m = re.exec(text);
    if (!m) continue;
    const body = text.slice(m[0].length).trim();
    const lines = body.split("\n").filter((l) => l.trim());
    let first = lines[0] ?? "";
    // Пачка «События доски (2):» — в краткую строку и первое событие из неё.
    const next = lines[1] && serviceMessage(lines[1].trim());
    if (first.endsWith(":") && next) first = `${first} ${next.gist}`;
    // «#92 «Название» (ea481c28, planning): ход закончен. Итог: …» → «#92 «Название»: ход закончен».
    first = first
      .replace(/ \([0-9a-f]{8}, [a-z_]+\)/, "")
      .replace(/\s*Итог:.*$/, ""); // i18n-ok: server message text
    return { from, gist: clip(first.trim(), 160), body };
  }
  return null;
}

/** Старые записи ленты о сжатии контекста (теперь оно видно только в полосе хода). */
const COMPACT_NOISE = [
  "Сжимаю контекст разговора…", // i18n-ok: old server notice
  "Контекст сжат, разговор продолжается.", // i18n-ok: old server notice
];

function isNoise(i: ChatItem): boolean {
  if (i.kind === "notice") return COMPACT_NOISE.includes(i.text);
  if (i.kind === "user")
    return i.text.startsWith("Сжать контекст (план сохранён):"); // i18n-ok: old server text
  return false;
}

/**
 * Лента без служебного шума: записи о сжатии и «Готово» хода, в котором ничего не видно
 * (итог сразу за итогом — служебный `/compact`). Ошибки остаются.
 */
export function quietService(items: ChatItem[]): ChatItem[] {
  let prev: ChatItem | undefined;
  let changed = false;
  const out: ChatItem[] = [];
  for (const i of items) {
    if (
      isNoise(i) ||
      (i.kind === "result" && !i.isError && prev?.kind === "result")
    ) {
      changed = true;
      continue;
    }
    out.push(i);
    prev = i;
  }
  return changed ? out : items;
}
