// Типы API: запросы разрешений и вопросы владельцу. Все импортируются через shared/types.ts.

export type ApprovalState = 'pending' | 'allowed' | 'denied' | 'answered' | 'expired';

/** Кто решил: уведомление на ПК, телефон, панель «Ждут решения», карточка в чате. */
export type ApprovalBy = 'pc' | 'phone' | 'ui' | 'chat';

/** Запрос разрешения, который ждёт человека (`GET /api/approvals`). */
export interface Approval {
  id: string;
  sessionId: string;
  sessionTitle: string;
  projectId: string;
  projectName: string;
  taskKey: string | null;
  toolName: string;
  /** Кто ждёт: «Claude», «OpenAI», «Gemini», «Cursor»… — по модели сессии (только Rust-сервер). */
  agent?: string;
  /** tool — можно ответить кнопкой; question и plan — только в панели; rule — предложение «Разрешать всегда»;
   * digest — «Нужны решения (N)»: вопросы владельцу пачкой, ответ на каждый — в карточке (`/api/decisions`);
   * budget — задача потратила бюджет; report — отчёт за сутки (`board/digest.rs`);
   * redmine — куратор или чат подготовил запись в Redmine (статус, новая задача): «Подтвердить / Изменить / Отмена»;
   * secret — секретный файл: значения владелец вводит в форме (`/api/secret-files/<id>`), модель их не видит. */
  kind: 'tool' | 'question' | 'plan' | 'rule' | 'digest' | 'budget' | 'report' | 'redmine' | 'secret';
  summary: string;
  /** Хэш-маршрут к сессии: `#/p/<проект>/t/<задача>?session=<id>`. */
  url: string;
  createdAt: string;
  state: ApprovalState;
  by: ApprovalBy | null;
  decidedAt: string | null;
  /** Запрос инструмента можно решить «Разрешать всегда» (не опасный, сессия умеет запомнить). */
  canRemember?: boolean;
  /** Что запомнит «Разрешать всегда»: части команды Bash или имя инструмента. */
  rememberLabel?: string[];
}

/** Поле формы секретного файла. */
export interface SecretField {
  name: string;
  label?: string;
  hint?: string;
  multiline: boolean;
}

/** Запрос секретного файла и предупреждения на сейчас (`GET /api/secret-files/<id>`); значений тут нет. */
export interface SecretFileView {
  request: {
    id: string;
    projectId: string;
    origin: string;
    path: string;
    fields: SecretField[];
    format: 'env' | 'json' | 'raw';
    note: string;
    createdAt: string;
  };
  projectName: string;
  exists: boolean;
  outsideHome: boolean;
  git: { inRepo: boolean; ignored: boolean; tracked: boolean };
}

/** Итог «Сохранить» (`POST /api/secret-files/<id>/save`): только имена и размер. */
export interface SecretFileResult {
  status: 'written';
  path: string;
  written: string[];
  kept: string[];
  skipped: string[];
  bytes: number;
  excluded: boolean;
}

/** Вопрос владельцу из карточки «Нужны решения» (`GET /api/decisions?digest=<id>`). */
export interface OwnerQuestion {
  id: string;
  projectId: string;
  projectName: string;
  target: { kind: 'plan'; item: number } | { kind: 'task'; task: string } | { kind: 'permit'; task: string; sessionId: string; requestId: string }
    | { kind: 'protected'; task: string; files: string[] };
  title: string;
  text: string;
  createdAt: string;
  digest: string | null;
  answered: string | null;
  urgent: boolean;
}

/** Ответ `POST /api/approvals/:id/decide`: already — решено раньше, этот ответ ничего не сделал. */
export interface ApprovalDecideReply {
  ok: boolean;
  already: boolean;
  id: string;
  state: ApprovalState;
  by: ApprovalBy | null;
  at: string | null;
  /** Действие по карточке не удалось (Redmine отказал) — карточка ждёт дальше. */
  error?: string;
}

// ---------- обновление S.L.V.S. из клона (GET /api/update, только Rust-сервер; с ПК и с телефона) ----------
