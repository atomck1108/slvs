import { useCallback, useEffect, useRef, useState } from 'react';
import type { UpdateStatus } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { copyText, useDesk, type ToastTone } from '../desk.ts';
import { t } from '../i18n/index.ts';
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
  if (sec < 60) return t('setup.banner.lessMinute');
  const m = Math.round(sec / 60);
  return t('setup.banner.minutes', { n: m });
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
      if (!s.configured) notify(t('setup.banner.unavailable'), 'error');
      else if (s.error) notify(t('setup.banner.checkError', { error: s.error }), 'error');
      else if (s.available) {
        setDismissed(null);
        writeKey(DISMISSED_KEY, '');
      } else if (s.noOrigin) notify(t('setup.banner.noOriginToast'), 'ok');
      else notify(t('setup.banner.latest', { ref: short(s.current) }), 'ok');
    });
  }, [manualTick, notify]);

  // После перезапуска новое приложение говорит, до чего обновилось.
  useEffect(() => {
    const to = status?.updated?.to;
    if (!to || readKey(TOASTED_KEY) === to) return;
    writeKey(TOASTED_KEY, to);
    notify(status?.updated?.rollback ? t('setup.banner.rolledBack', { ref: short(to) }) : t('setup.banner.updatedTo', { ref: short(to) }), 'ok');
  }, [status?.updated?.to, status?.updated?.rollback, notify]);

  if (!status?.configured) return null;

  const apply = async () => {
    setStarting(true);
    try {
      const s = await api<UpdateStatus>('/api/update/apply', { json: {} });
      setStatus(s);
      if (s.started?.kind === 'task')
        notify(t('setup.banner.taskStarted', { n: s.started.number }), 'ok');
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
    const stage = restarting ? t('setup.banner.restarting') : (status.stage?.label ?? t('setup.banner.preparing'));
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
            <strong>{restarting ? t('setup.banner.restartingTitle') : t('setup.banner.updatingTo', { ref: short(status.latest || status.current) })}</strong>
            <span className="muted">
              {step}
              {stage}
            </span>
            <span className="update-pct">{pct}%</span>
            {!restarting && status.etaSec !== null && <span className="muted">{t('setup.banner.eta', { time: minutes(status.etaSec) })}</span>}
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
                ? t('setup.banner.reconnect')
                : t('setup.banner.windowReopens')}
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
            <strong>{t('setup.banner.failed')}</strong>
            <span>{status.runError}</span>
          </div>
          {status.logTail.length > 0 && <pre className="update-tail mono">{status.logTail.slice(-4).join('\n')}</pre>}
          {status.logPath && <div className="update-log muted">{t('setup.banner.logPath', { path: status.logPath })}</div>}
        </div>
        <div className="update-actions">
          {status.canApply && (
            <button
              className="btn primary small"
              onClick={() => void apply()}
              disabled={starting}
            >
              {t('setup.banner.retry')}
            </button>
          )}
          <button
            className="btn ghost small"
            onClick={() => {
              setFailedDismissed(String(status.runStarted));
              writeKey(FAILED_KEY, String(status.runStarted));
            }}
          >
            {t('setup.banner.hide')}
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
            {t('setup.banner.taskNote')}
          </div>
        </div>
        <div className="update-actions">
          <a
            className="btn small"
            href={taskHref}
          >
            {t('setup.banner.openTask')}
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
              {t('setup.banner.hide')}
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
            <strong>{t('setup.banner.updatedBanner', { ref: short(fresh.to) })}</strong>
            <span className="muted">{t('setup.banner.rollbackHint', { ref: short(status.rollback.commit) })}</span>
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
            {t('setup.banner.hide')}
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
            <strong>{t('setup.banner.connectRepo')}</strong>
            <span>
              {t('setup.banner.connectRepoText')}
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
            {t('setup.banner.configure')}
          </button>
          <button
            className="btn ghost small"
            onClick={() => setOwnRepoSnoozed(true)}
            title={t('setup.banner.laterTitle')}
          >
            {t('setup.banner.later')}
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
          {release ? t('setup.banner.releaseTitle', { latest: status.latest, current: status.current }) : merged ? updateTaskLine(task) : updateTitle(n, local)}
        </span>
        {status.commits.length + localCommits.length + notes.length > 0 && (
          <button
            className="btn ghost small"
            onClick={() => setOpen(!open)}
            aria-expanded={open}
          >
            {t('setup.banner.whatsNew')} {open ? '▴' : '▾'}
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
              {t('setup.banner.release')}
            </a>
          )}
          {command ? (
            <button
              className="btn primary small"
              onClick={() => void copyText(command, notify)}
              title={t('setup.banner.commandTitle')}
            >
              <Icon name="copy" />
              {t('setup.banner.copyCommand')}
            </button>
          ) : (
            <button
              className="btn primary small"
              onClick={() => void apply()}
              disabled={!status.canApply || starting}
              title={
                status.blocked ??
                (release
                  ? t('setup.banner.applyRelease', { asset: status.asset ?? t('setup.banner.assetFallback') })
                  : merged
                    ? t('setup.banner.applyMerged')
                    : status.noOrigin
                      ? t('setup.banner.applyNoOrigin')
                      : status.diverged
                        ? t('setup.banner.applyDiverged', { branch: status.branch })
                        : t('setup.banner.applyPull', { branch: status.branch }))
              }
            >
              {starting ? <span className="spinner small" /> : null}
              {merged ? t('setup.banner.install') : t('setup.banner.update')}
            </button>
          )}
          <button
            className="btn ghost small"
            onClick={() => {
              setDismissed(key);
              writeKey(DISMISSED_KEY, key);
            }}
            title={t('setup.banner.laterTitle2')}
          >
            {t('setup.banner.later')}
          </button>
        </div>
      </div>
      {command && (
        <div className="update-note">
          {t('setup.banner.updatedBy', { manager: status.kind === 'arch' ? t('setup.banner.pacman') : status.kind === 'brew' ? 'Homebrew' : 'Scoop' })}
          <code>{command}</code>
        </div>
      )}
      {(status.blocked || status.error) && (
        <div className="update-note">{status.blocked ?? t('setup.banner.lastCheckFailed', { error: status.error ?? '' })}</div>
      )}
      {status.noOrigin && (
        <div className="update-note">
          {t('setup.banner.noOriginNote')}{' '}
          {status.installProject && <a href={`#/p/${status.installProject}/settings`}>{t('setup.banner.connectLink')}</a>}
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
          {status.count > status.commits.length && <li className="muted">{t('setup.banner.andMore', { n: status.count - status.commits.length })}</li>}
          {localCommits.length > 0 && <li className="muted">{t('setup.banner.localNotInstalled')}</li>}
          {localCommits.map((c) => (
            <li key={`l-${c.sha}`}>
              <code>{short(c.sha)}</code> {c.subject}
            </li>
          ))}
          {local > localCommits.length && <li className="muted">{t('setup.banner.andMore', { n: local - localCommits.length })}</li>}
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
      title={t('setup.banner.rollbackTitle', { ref: short(prev.commit), time: prev.time ? t('setup.banner.rollbackTime', { time: prev.time.slice(0, 16).replace('T', ' ') }) : '' })}
      onClick={() => {
        if (!confirm(t('setup.banner.rollbackConfirm', { ref: short(prev.commit) }))) return;
        setBusy(true);
        void api<UpdateStatus>('/api/update/rollback', { json: {} })
          .then((s) => onDone?.(s))
          .catch((e) => notify(errorText(e), 'error'))
          .finally(() => setBusy(false));
      }}
    >
      {busy ? <span className="spinner small" /> : null}
      {t('setup.banner.rollback')}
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
      {t('setup.banner.check')}
    </button>
  );
}
