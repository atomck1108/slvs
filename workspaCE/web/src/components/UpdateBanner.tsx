import { useCallback, useEffect, useRef, useState } from 'react';
import type { UpdateStatus } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { copyText, useDesk, type ToastTone } from '../desk.ts';
import { plural } from '../format.ts';
import { Icon } from './Icon.tsx';
import { isRelease, shortRef, updateKey, updateTaskLine, updateTitle } from '../updateText.ts';

const DISMISSED_KEY = 'slvs.update.dismissed';
const FAILED_KEY = 'slvs.update.failedDismissed';
const TOASTED_KEY = 'slvs.update.toasted';
const TASK_DISMISSED_KEY = 'slvs.update.taskDismissed';
const ROLLBACK_DISMISSED_KEY = 'slvs.update.rollbackDismissed';
const BUSY: UpdateStatus['state'][] = ['pulling', 'building', 'restarting'];

function readKey(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeKey(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // без памяти: плашка вернётся после перезагрузки
  }
}

const short = shortRef;

function minutes(sec: number): string {
  if (sec < 60) return 'меньше минуты';
  const m = Math.round(sec / 60);
  return plural(m, 'минута', 'минуты', 'минут');
}

/**
 * Плашка «Вышла новая версия» под верхней панелью: что нового, «Обновить» и ход сборки с полосой.
 * На ПК и на привязанном телефоне (`remote`). Клон с install.json — коммиты и сборка; готовая сборка —
 * версия и заметки релиза, скачивание и установка кнопкой (Windows, macOS) или команда менеджера пакетов.
 */
export function UpdateBanner({
  eventTick,
  manualTick,
  notify,
  remote = false,
  projectId,
}: {
  /** Растёт на каждое `update-changed`. */
  eventTick: number;
  /** Растёт на `update-changed` с `manual` — проверка из меню трея или кнопкой. */
  manualTick: number;
  notify: (text: string, tone?: ToastTone) => void;
  /** Страница открыта с телефона: панель перезапустится без окна, страница переподключится. */
  remote?: boolean;
  /** Открытый проект: в проекте с клоном установки без origin плашка предлагает подключить свой репозиторий. */
  projectId?: string;
}) {
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  const [lost, setLost] = useState(false);
  const [open, setOpen] = useState(false);
  const [starting, setStarting] = useState(false);
  const [dismissed, setDismissed] = useState(() => readKey(DISMISSED_KEY));
  const [failedDismissed, setFailedDismissed] = useState(() => readKey(FAILED_KEY));
  const [taskDismissed, setTaskDismissed] = useState(() => readKey(TASK_DISMISSED_KEY));
  const [rollbackDismissed, setRollbackDismissed] = useState(() => readKey(ROLLBACK_DISMISSED_KEY));
  // «Позже» у предложения подключить свой репозиторий — до перезагрузки страницы.
  const [ownRepoSnoozed, setOwnRepoSnoozed] = useState(false);
  // Полоса не идёт назад и в самом окне (на случай перезапуска сервера посреди сборки).
  const maxProgress = useRef<{ run: number | null; value: number }>({ run: null, value: 0 });
  const wasRestarting = useRef(false);

  const load = useCallback(async () => {
    try {
      const s = await api<UpdateStatus>('/api/update');
      setLost(false);
      // Окно в браузере пережило перезапуск — подхватываем новый фронт.
      if (wasRestarting.current && !BUSY.includes(s.state)) {
        wasRestarting.current = false;
        if (!('__TAURI_INTERNALS__' in window)) location.reload();
      }
      setStatus(s);
    } catch {
      setLost(true);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load, eventTick]);

  const busy = status ? BUSY.includes(status.state) : false;
  const restarting = status?.state === 'restarting' || (wasRestarting.current && lost);
  if (status?.state === 'restarting') wasRestarting.current = true;

  // Пока идёт сборка — опрос раз в 1,5 с, иначе раз в 10 минут (проверку раз в 30 минут делает сервер).
  useEffect(() => {
    const every = busy || restarting ? 1500 : 10 * 60_000;
    const timer = setInterval(() => void load(), every);
    return () => clearInterval(timer);
  }, [busy, restarting, load]);

  // Ручная проверка: если обновлений нет — так и сказать; если есть — плашку показать снова.
  const lastManual = useRef(manualTick);
  useEffect(() => {
    if (manualTick === lastManual.current) return;
    lastManual.current = manualTick;
    void api<UpdateStatus>('/api/update').then((s) => {
      setStatus(s);
      if (!s.configured) notify('Обновление из программы недоступно для этой установки: поставьте S.L.V.S. скриптом install-linux.sh или из релиза', 'error');
      else if (s.error) notify(`Проверка обновлений: ${s.error}`, 'error');
      else if (s.available) {
        setDismissed(null);
        writeKey(DISMISSED_KEY, '');
      } else if (s.noOrigin) notify('Своего репозитория нет: подключите его в настройках проекта S.L.V.S. — тогда обновления и слияния пойдут в ваш git', 'ok');
      else notify(`Установлена последняя версия (${short(s.current)})`, 'ok');
    });
  }, [manualTick, notify]);

  // После перезапуска новое приложение говорит, до чего обновилось.
  useEffect(() => {
    const to = status?.updated?.to;
    if (!to || readKey(TOASTED_KEY) === to) return;
    writeKey(TOASTED_KEY, to);
    notify(status?.updated?.rollback ? `S.L.V.S. откачен на прежнюю сборку ${short(to)}` : `S.L.V.S. обновлён до ${short(to)}`, 'ok');
  }, [status?.updated?.to, status?.updated?.rollback, notify]);

  if (!status?.configured) return null;

  const apply = async () => {
    setStarting(true);
    try {
      const s = await api<UpdateStatus>('/api/update/apply', { json: {} });
      setStatus(s);
      if (s.started?.kind === 'task')
        notify(`У вас свои правки: заведена задача обновления #${s.started.number} — слияние идёт в её worktree, спорные места придут вопросом`, 'ok');
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setStarting(false);
    }
  };

  if (busy || restarting) {
    const run = status.runStarted;
    if (maxProgress.current.run !== run) maxProgress.current = { run, value: 0 };
    const value = restarting ? 1 : Math.max(maxProgress.current.value, status.progress);
    maxProgress.current.value = value;
    const pct = Math.round(value * 100);
    const stage = restarting ? 'Перезапуск…' : (status.stage?.label ?? 'Подготовка');
    const step = status.stage && !restarting ? `${status.stage.index}/${status.stage.total} · ` : '';
    const last = status.logTail[status.logTail.length - 1];
    return (
      <div
        className="update-banner busy"
        role="status"
      >
        <span className="spinner small" />
        <div className="update-progress">
          <div className="update-progress-head">
            <strong>{restarting ? 'Перезапуск S.L.V.S.…' : `Обновляю S.L.V.S. до ${short(status.latest || status.current)}`}</strong>
            <span className="muted">
              {step}
              {stage}
            </span>
            <span className="update-pct">{pct}%</span>
            {!restarting && status.etaSec !== null && <span className="muted">осталось ~{minutes(status.etaSec)}</span>}
          </div>
          <div
            className="update-bar"
            role="progressbar"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={pct}
          >
            <div
              className="update-bar-fill"
              style={{ transform: `translateX(${pct - 100}%)` }}
            />
          </div>
          {!restarting && last && (
            <div
              className="update-log mono"
              title={status.logPath ?? undefined}
            >
              {last}
            </div>
          )}
          {restarting && (
            <div className="update-log muted">
              {remote
                ? 'Панель перезапускается — страница переподключится сама.'
                : 'Окно закроется и откроется уже новая версия.'}
            </div>
          )}
        </div>
      </div>
    );
  }

  if (status.state === 'failed' && failedDismissed !== String(status.runStarted)) {
    return (
      <div
        className="update-banner failed"
        role="alert"
      >
        <Icon name="alert" />
        <div className="update-progress">
          <div className="update-progress-head">
            <strong>Обновление не удалось</strong>
            <span>{status.runError}</span>
          </div>
          {status.logTail.length > 0 && <pre className="update-tail mono">{status.logTail.slice(-4).join('\n')}</pre>}
          {status.logPath && <div className="update-log muted">Журнал: {status.logPath}. Работает прежняя версия.</div>}
        </div>
        <div className="update-actions">
          {status.canApply && (
            <button
              className="btn primary small"
              onClick={() => void apply()}
              disabled={starting}
            >
              Повторить
            </button>
          )}
          <button
            className="btn ghost small"
            onClick={() => {
              setFailedDismissed(String(status.runStarted));
              writeKey(FAILED_KEY, String(status.runStarted));
            }}
          >
            Скрыть
          </button>
        </div>
      </div>
    );
  }

  // Задача обновления поверх своих правок: идёт, ждёт ответа или закрыта без слияния.
  const task = status.updateTask;
  const taskHref = task ? `#/p/${encodeURIComponent(task.project)}/board?task=${task.number}` : '';
  if (task && task.state !== 'merged' && taskDismissed !== `${task.id}:${task.state}`) {
    return (
      <div
        className={`update-banner${task.state === 'running' ? ' busy' : ''}`}
        role="status"
      >
        {task.state === 'running' ? <span className="spinner small" /> : <Icon name={task.state === 'blocked' ? 'alert' : 'download'} />}
        <div className="update-progress">
          <div className="update-progress-head">
            <strong>{updateTaskLine(task)}</strong>
          </div>
          <div className="update-log muted">
            Рабочее дерево клона не трогается; установить можно будет только после зелёных проверок и слияния.
          </div>
        </div>
        <div className="update-actions">
          <a
            className="btn small"
            href={taskHref}
          >
            Открыть задачу
          </a>
          {task.state !== 'running' && (
            <button
              className="btn ghost small"
              onClick={() => {
                const k = `${task.id}:${task.state}`;
                setTaskDismissed(k);
                writeKey(TASK_DISMISSED_KEY, k);
              }}
            >
              Скрыть
            </button>
          )}
        </div>
      </div>
    );
  }

  // Только что обновились: прежняя сборка рядом — можно откатиться.
  const fresh = status.updated;
  if (fresh && !fresh.rollback && status.rollback && !status.available && rollbackDismissed !== fresh.to) {
    return (
      <div className="update-banner">
        <Icon name="download" />
        <div className="update-progress">
          <div className="update-progress-head">
            <strong>S.L.V.S. обновлён до {short(fresh.to)}</strong>
            <span className="muted">Что-то не так — можно вернуть прежнюю сборку {short(status.rollback.commit)}.</span>
          </div>
        </div>
        <div className="update-actions">
          <RollbackButton
            status={status}
            notify={notify}
            onDone={setStatus}
          />
          <button
            className="btn ghost small"
            onClick={() => {
              setRollbackDismissed(fresh.to);
              writeKey(ROLLBACK_DISMISSED_KEY, fresh.to);
            }}
          >
            Скрыть
          </button>
        </div>
      </div>
    );
  }

  // Своего репозитория нет (установка из архива): в проекте с клоном установки панель сама
  // предлагает его настроить. «Позже» — до перезагрузки страницы. Если есть что ставить — ниже
  // обычная плашка обновления с напоминанием.
  if (status.noOrigin && !status.available && !ownRepoSnoozed && status.installProject && status.installProject === projectId) {
    return (
      <div className="update-banner">
        <Icon name="download" />
        <div className="update-progress">
          <div className="update-progress-head">
            <strong>Подключите свой репозиторий</strong>
            <span>
              S.L.V.S. поставлен из архива: у клона нет origin, и слияния задач не уходят в ваш git. Создайте пустой репозиторий на GitHub или GitLab и вставьте
              его адрес в настройках проекта — «Обновить» и слияния будут работать с ним.
            </span>
          </div>
        </div>
        <div className="update-actions">
          <button
            className="btn primary small"
            onClick={() => {
              location.hash = `#/p/${status.installProject}/settings`;
            }}
          >
            Настроить
          </button>
          <button
            className="btn ghost small"
            onClick={() => setOwnRepoSnoozed(true)}
            title="Напомнить после перезагрузки страницы"
          >
            Позже
          </button>
        </div>
      </div>
    );
  }

  // «Позже» — до следующего нового коммита в origin или в клоне.
  const key = updateKey(status);
  if (!status.available || dismissed === key || dismissed === status.latest) return null;
  const n = status.count || status.commits.length;
  const local = status.localCount ?? 0;
  const localCommits = status.localCommits ?? [];
  const merged = task?.state === 'merged';
  const release = isRelease(status);
  const notes = release ? (status.notes ?? '') : '';
  const command = release ? status.command : undefined;
  return (
    <div className={`update-banner${open ? ' open' : ''}`}>
      <div className="update-row">
        <Icon name="download" />
        <span className="update-title">
          {release ? `Вышла S.L.V.S. ${status.latest} (у вас ${status.current})` : merged ? updateTaskLine(task) : updateTitle(n, local)}
        </span>
        {status.commits.length + localCommits.length + notes.length > 0 && (
          <button
            className="btn ghost small"
            onClick={() => setOpen(!open)}
            aria-expanded={open}
          >
            Что нового {open ? '▴' : '▾'}
          </button>
        )}
        <div className="update-actions">
          {release && status.releaseUrl && (
            <a
              className="btn ghost small"
              href={status.releaseUrl}
              target="_blank"
              rel="noreferrer"
            >
              Релиз
            </a>
          )}
          {command ? (
            <button
              className="btn primary small"
              onClick={() => void copyText(command, notify)}
              title="Эту установку обновляет менеджер пакетов: выполните команду в терминале"
            >
              <Icon name="copy" />
              Скопировать команду
            </button>
          ) : (
            <button
              className="btn primary small"
              onClick={() => void apply()}
              disabled={!status.canApply || starting}
              title={
                status.blocked ??
                (release
                  ? `скачать ${status.asset ?? 'файл релиза'}, сверить размер и sha256, установить; приложение перезапустится само, при ошибке останется прежняя версия`
                  : merged
                    ? 'сборка влитого обновления; приложение перезапустится само, прежняя сборка останется для отката'
                    : status.noOrigin
                      ? `локальные коммиты клона (слитые задачи доски) и сборка; приложение перезапустится само`
                      : status.diverged
                        ? `задача обновления: слияние origin/${status.branch} с вашими правками в отдельном worktree, проверки и ревью; клон не трогается, ставится потом этой же кнопкой`
                        : `git pull и сборка (${status.branch}); приложение перезапустится само`)
              }
            >
              {starting ? <span className="spinner small" /> : null}
              {merged ? 'Установить' : 'Обновить'}
            </button>
          )}
          <button
            className="btn ghost small"
            onClick={() => {
              setDismissed(key);
              writeKey(DISMISSED_KEY, key);
            }}
            title="Скрыть до следующей новой версии"
          >
            Позже
          </button>
        </div>
      </div>
      {command && (
        <div className="update-note">
          Эту установку обновляет {status.kind === 'arch' ? 'pacman (нужен root)' : status.kind === 'brew' ? 'Homebrew' : 'Scoop'}: <code>{command}</code>
        </div>
      )}
      {(status.blocked || status.error) && (
        <div className="update-note">{status.blocked ?? `Последняя проверка не удалась: ${status.error}`}</div>
      )}
      {status.noOrigin && (
        <div className="update-note">
          Свой репозиторий не подключён — ставится локальная сборка клона (слитые задачи доски).{' '}
          {status.installProject && <a href={`#/p/${status.installProject}/settings`}>Подключить свой репозиторий</a>}
        </div>
      )}
      {open && notes && <div className="update-notes">{notes}</div>}
      {open && !release && (
        <ul className="update-commits">
          {status.commits.map((c) => (
            <li key={c.sha}>
              <code>{short(c.sha)}</code> {c.subject}
            </li>
          ))}
          {status.count > status.commits.length && <li className="muted">…и ещё {status.count - status.commits.length}</li>}
          {localCommits.length > 0 && <li className="muted">Локальные изменения, не установлены:</li>}
          {localCommits.map((c) => (
            <li key={`l-${c.sha}`}>
              <code>{short(c.sha)}</code> {c.subject}
            </li>
          ))}
          {local > localCommits.length && <li className="muted">…и ещё {local - localCommits.length}</li>}
        </ul>
      )}
    </div>
  );
}

/** «Откатить»: вернуть прежнюю сборку (`install-linux.sh --rollback`); без неё — ничего. */
export function RollbackButton({
  status,
  notify,
  onDone,
}: {
  status: UpdateStatus;
  notify: (text: string, tone?: ToastTone) => void;
  onDone?: (s: UpdateStatus) => void;
}) {
  const [busy, setBusy] = useState(false);
  const prev = status.rollback;
  if (!prev) return null;
  return (
    <button
      className="btn small"
      disabled={busy}
      title={`Вернуть прежнюю сборку ${short(prev.commit)}${prev.time ? ` (поставлена ${prev.time.slice(0, 16).replace('T', ' ')})` : ''}; приложение перезапустится`}
      onClick={() => {
        if (!confirm(`Откатить S.L.V.S. на прежнюю сборку ${short(prev.commit)}? Приложение перезапустится.`)) return;
        setBusy(true);
        void api<UpdateStatus>('/api/update/rollback', { json: {} })
          .then((s) => onDone?.(s))
          .catch((e) => notify(errorText(e), 'error'))
          .finally(() => setBusy(false));
      }}
    >
      {busy ? <span className="spinner small" /> : null}
      Откатить
    </button>
  );
}

/** Откат из карточки «Версия S.L.V.S.»: показывается, только если прежняя сборка есть. */
export function RollbackCard() {
  const { notify } = useDesk();
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  useEffect(() => {
    void api<UpdateStatus>('/api/update')
      .then(setStatus)
      .catch(() => {});
  }, []);
  if (!status?.rollback) return null;
  return (
    <RollbackButton
      status={status}
      notify={notify}
      onDone={setStatus}
    />
  );
}

/** Кнопка «Проверить обновления» (ПК и телефон): итог покажет плашка или всплывашка по событию `manual`. */
export function CheckUpdatesButton() {
  const [busy, setBusy] = useState(false);
  return (
    <button
      className="btn small"
      disabled={busy}
      onClick={() => {
        setBusy(true);
        void api('/api/update/check', { json: {} })
          .catch(() => {})
          .finally(() => setBusy(false));
      }}
    >
      {busy ? <span className="spinner small" /> : <Icon name="refresh" />}
      Проверить обновления
    </button>
  );
}
