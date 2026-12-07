# desk-claude ↔ desk-server

`desk-claude` — сессии Claude Code без `@anthropic-ai/claude-agent-sdk`: крейт сам запускает
`claude --output-format stream-json --verbose --input-format stream-json …` и ведёт управляющий
протокол SDK 0.3.302 (`initialize`, `can_use_tool`, `hook_callback`, `control_cancel_request`,
`interrupt`, `set_permission_mode`). Порт `claude.ts`, `claude-store.ts`, `permission-rules.ts`
и нужных им частей `uploads.ts`, `cliproxy.ts`, `projects.ts`.

## Подключение

Адаптер `ClaudeBackend` — `crates/desk-server/src/claude_backend.rs` (`DeskClaudeBackend`).
В `main.rs` (пока пустой) вместо `StubBackend`:

```rust
let backend: SharedBackend = desk_server::claude_backend::DeskClaudeBackend::new(DATA_DIR.clone(), host.clone());
```

- Вызывать внутри tokio-рантайма: конструктор запускает пересылку событий и проверку простоя
  (раз в 10 мин, закрывает сессии без подписчиков, простоявшие 3 ч; координаторы и `running` — нет).
- `data_dir` должен быть тем же `DATA_DIR`, что у панели: там `sessions.json`, `permissions.json`,
  `uploads/`. Форматы файлов — как у TS, приложения можно запускать по очереди на одних данных.
  Файлы перечитываются перед каждой записью, но одновременная работа TS и Rust не поддерживается.
- События менеджера уходят в `ClaudeHost`: `SessionsChanged` → `emit(sessions-changed)`;
  `TasksChanged` → `invalidate_git()` + `emit(tasks-changed, source claude)`;
  `PermissionWaiting` → `notify({ title: "Claude ждёт · <project_name>", body: "<title> — <что>", url, tag: "perm:<id>" })`.

## Что не совпало с `claude_api.rs`

- `ClaudeLaunch.executable = None`: встроенного в SDK бинарника нет, ищется `CLAUDE_PATH`,
  потом `PATH` (на Windows с `PATHEXT`), потом `~/.local/bin`, `~/.claude/local` (`desk_claude::find_claude`).
- `ClaudeHost::attachment_from_path` не используется: история восстанавливает вложения сама,
  по `DATA_DIR/uploads` (тот же `data_dir`).
- Общие типы (`SessionState`, `ClaudeSetup`, статусы, вложения) сервер берёт отсюда как есть
  (`pub use`). `ChatItem`, `SessionEvent`, `StoredSession`, `PermissionAnswer` у него свои и
  переводятся явными `From` в `claude_backend.rs`, без `serde_json::Value`; тест
  `claude_backend::tests::from_matches_value_round_trip` сверяет их JSON с прежним переводом
  через `Value`. `durationMs` у меня `u64`, у сервера `f64` (наружу `7002.0`) — оба принимаются.
- `ClaudeBackend` не даёт управлять «Разрешать всегда» (в TS `listRules`/`forgetRule` есть, маршрутов нет).
  Если понадобятся — `manager().rules()` (`list`, `forget`, `reload`).
- Ошибки: «Сессия не найдена или уже закрыта» → `SessionNotFound`, остальное → `Failed(текст)`.
- `subscribe`: отставший получатель (переполнен broadcast на 4096 событий) получает новый `snapshot`.
- В `desk-claude` есть свои порты `uploads.ts` (`uploads::Uploads`), `cliproxy.ts` (`cliproxy::cliproxy_target`)
  и `claudeSetup` (`setup::Projects`). Серверу их можно не дублировать.

## Чем отличается от SDK

- Окружение как у SDK: `CLAUDE_CODE_ENTRYPOINT=sdk-ts`, `CLAUDE_CODE_SDK_READS_SESSION_STATE=1`,
  без `NODE_OPTIONS`/`DEBUG`; `CLAUDE_AGENT_SDK_VERSION` не ставится.
- Закрытие: stdin закрывается, через 3 с процесс убивается (SDK шлёт SIGTERM).
- Не реализовано (панели не нужно): SDK MCP-серверы, `pending_permission_requests` при `initialize`,
  elicitation, `request_user_dialog`, OAuth-refresh; такие запросы получают ответ-ошибку.
- Свои управляющие запросы ждут ответа не больше 60 с.
- История — упрощённый `getSessionMessages`: ветка от последнего листа, добираются параллельные куски
  ответа (тот же `message.id`) и `tool_result`, переподвешивается `compactMetadata.preservedSegment`;
  `preservedMessages` и `queued_command` не разбираются. Время элементов — из транскрипта, а не «сейчас».
- При падении процесса висящие карточки помечаются `cancelled` (в TS оставались `pending`).

## Тесты

- `cargo test -p desk-claude` — разбор, правила, хранилище, сессии против `fake-claude`
  (`src/bin/fake_claude.rs`: сценарии и проигрывание записей настоящего CLI из `tests/fixtures`).
- `cargo test -p desk-claude --test real_cli -- --ignored --nocapture` — против настоящего `claude`
  (нужен вход; haiku, несколько центов): разрешение, режим, прерывание, продолжение с историей.
