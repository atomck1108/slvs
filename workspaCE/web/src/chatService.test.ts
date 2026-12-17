import assert from "node:assert/strict";
import type { ChatItem } from "../../shared/types.ts";
import { quietService, serviceMessage } from "./chatService.ts";

const board = serviceMessage(
  "[доска] #92 «Звук и названия» (ea481c28, planning): ход закончен. Итог: ## План\n\nшаги",
);
assert.equal(board?.from, "panel");
assert.equal(board?.gist, "#92 «Звук и названия»: ход закончен.");
assert.ok(board?.body.startsWith("#92"));
assert.equal(
  serviceMessage(
    "[S.L.V.S.] События доски (2):\n[доска] #86 «Модалка» (9a91431e, running): ход закончен. Итог: готово\n[доска] #87 …",
  )?.gist,
  "События доски (2): #86 «Модалка»: ход закончен.",
);
assert.equal(serviceMessage("[куратор] сделай так")?.from, "curator");
assert.equal(serviceMessage("▶ продолжаю после перезапуска")?.gist, "продолжаю после перезапуска");
assert.equal(serviceMessage("[из Telegram] привет"), null);
assert.equal(serviceMessage("обычное сообщение"), null);

const result = (id: string, isError = false): ChatItem => ({
  kind: "result",
  id,
  ts: "",
  costUsd: 0,
  durationMs: 1,
  turns: 1,
  isError,
  text: null,
});
const user = (id: string, text: string): ChatItem => ({
  kind: "user",
  id,
  ts: "",
  text,
  withContext: false,
});
const items: ChatItem[] = [
  user("u1", "привет"),
  result("r1"),
  user("u2", "Сжать контекст (план сохранён): контекст больше порога"),
  {
    kind: "notice",
    id: "n1",
    ts: "",
    level: "info",
    text: "Сжимаю контекст разговора…",
  },
  {
    kind: "notice",
    id: "n2",
    ts: "",
    level: "info",
    text: "Контекст сжат, разговор продолжается.",
  },
  result("r2"),
  result("r3", true),
];
assert.deepEqual(
  quietService(items).map((i) => i.id),
  ["u1", "r1", "r3"],
);
const clean = [user("u1", "привет"), result("r1")];
assert.equal(quietService(clean), clean);
console.log("chatService ok");
