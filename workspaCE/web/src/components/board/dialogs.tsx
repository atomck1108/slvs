// Диалоги доски: новая задача, настройки моделей доски, запуск агента задачи.
import { useEffect, useRef, useState } from 'react';
import type { AgtxTask, BoardModels, ModelsInfo, TaskPriority } from '../../../../shared/types.ts';
import { api, errorText } from '../../api.ts';
import { AttachButton, AttachList, DropHint, messageFiles, useAttachments } from '../Attachments.tsx';
import { RedmineRepoField } from '../RedmineBoard.tsx';
import { Icon } from '../Icon.tsx';
import { AUTO_OPTION, DEFAULT_OPTION, ModelPicker } from '../ModelPicker.tsx';
import { NewTaskBudget } from '../Budget.tsx';
import { PRIORITIES } from '../BoardPriority.tsx';
import { modelName } from './labels.ts';
import { EFFORTS, ModelTag, RouteText } from './ModelTag.tsx';

export function NewTaskDialog({
  projectId,
  info,
  routerOn,
  tasks,
  onClose,
  onCreated,
}: {
  projectId: string;
  info: ModelsInfo | null;
  routerOn: boolean;
  tasks: AgtxTask[];
  onClose: () => void;
  onCreated: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [title, setTitle] = useState('');
  const [description, setDescription] = useState('');
  const [acceptance, setAcceptance] = useState('');
  const [deps, setDeps] = useState<string[]>([]);
  const [model, setModel] = useState('');
  const [effort, setEffort] = useState('');
  const [repo, setRepo] = useState('');
  const [priority, setPriority] = useState<TaskPriority>('normal');
  const [budget, setBudget] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const attach = useAttachments(setError);

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      const attachments = await attach.payload();
      // Больше 10 файлов — пачками заранее, у задачи они путями (как в чате).
      const files = attachments.length ? await messageFiles(projectId, attachments) : {};
      await api(`/api/p/${projectId}/board/tasks`, {
        json: {
          title,
          description,
          referencedTasks: deps,
          ...files,
          model: model || undefined,
          effort: effort || undefined,
          repo: repo || undefined,
          priority: priority !== 'normal' ? priority : undefined,
          acceptance: acceptance.trim() ? acceptance.trim() : undefined,
          budget: Number(budget.replace(',', '.')) > 0 ? Number(budget.replace(',', '.')) : undefined,
        },
      });
      attach.clear();
      onCreated();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  const open = tasks.filter((t) => t.status !== 'done');
  return (
    <dialog
      ref={dialog}
      className={`dialog attach-zone${attach.dragging ? ' dragging' : ''}`}
      onClose={onClose}
      {...attach.dropProps}
    >
      {attach.dragging && <DropHint />}
      <h2>Новая задача на доску</h2>
      <RedmineRepoField
        projectId={projectId}
        value={repo}
        onChange={setRepo}
      />
      <label className="field">
        <span>Заголовок</span>
        <input
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          autoFocus
        />
      </label>
      <label className="field">
        <span>Важность (очередь запускает сначала срочные)</span>
        <select
          value={priority}
          onChange={(e) => setPriority(e.target.value as TaskPriority)}
        >
          {PRIORITIES.map((p) => (
            <option
              key={p.value}
              value={p.value}
            >
              {p.label}
            </option>
          ))}
        </select>
      </label>
      <label className="field">
        <span>Описание: что сделать</span>
        <textarea
          value={description}
          rows={6}
          onChange={(e) => setDescription(e.target.value)}
          onPaste={attach.onPaste}
        />
      </label>
      <label className="field">
        <span>Готово, когда… (критерии: по ним план, ревью и проверка перед слиянием)</span>
        <textarea
          value={acceptance}
          rows={3}
          placeholder="кнопка сохраняет черновик; тесты зелёные"
          onChange={(e) => setAcceptance(e.target.value)}
        />
      </label>
      <NewTaskBudget
        projectId={projectId}
        value={budget}
        onChange={setBudget}
      />
      <div className="field">
        <span>Файлы: пути попадут в описание, агент прочитает их сам</span>
        <AttachList
          files={attach.files}
          onRemove={attach.remove}
        />
        <div>
          <AttachButton
            onFiles={(f) => void attach.add(f)}
            disabled={saving}
          />
        </div>
      </div>
      <div className="field">
        <span>Модель агента</span>
        <div>
          <ModelPicker
            info={info}
            value={model}
            onChange={setModel}
            projectId={projectId}
            title="Модель агента задачи"
            defaultLabel="Как в настройках доски"
            defaultSub={routerOn ? 'по умолчанию — Авто: Grok прочитает задачу сразу после создания' : 'модель агентов доски'}
            special={routerOn ? [AUTO_OPTION, DEFAULT_OPTION] : [DEFAULT_OPTION]}
          />
        </div>
      </div>
      <label className="field">
        <span>Уровень рассуждения (у моделей без него не применяется)</span>
        <select
          value={effort}
          onChange={(e) => setEffort(e.target.value)}
        >
          <option value="">Как у доски</option>
          {EFFORTS.map((l) => (
            <option
              key={l}
              value={l}
            >
              {l}
            </option>
          ))}
        </select>
      </label>
      {open.length > 0 && (
        <fieldset className="field">
          <span>Зависит от</span>
          <div className="dep-list">
            {open.map((t) => (
              <label
                key={t.id}
                className="inline-check small"
              >
                <input
                  type="checkbox"
                  checked={deps.includes(t.id)}
                  onChange={(e) => setDeps(e.target.checked ? [...deps, t.id] : deps.filter((d) => d !== t.id))}
                />
                {t.title}
              </label>
            ))}
          </div>
        </fieldset>
      )}
      {error && <div className="banner error">{error}</div>}
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          Отмена
        </button>
        <button
          className="btn primary"
          disabled={!title.trim() || saving}
          onClick={() => void save()}
        >
          Добавить в Backlog
        </button>
      </div>
    </dialog>
  );
}

/** Настройки доски: модель агентов по умолчанию и запасная модель на время остановки Claude. */
export function BoardSettingsDialog({
  projectId,
  models,
  info,
  onClose,
  onSaved,
}: {
  projectId: string;
  models: BoardModels;
  info: ModelsInfo | null;
  onClose: () => void;
  onSaved: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [def, setDef] = useState(models.defaultModel ?? '');
  const [fallback, setFallback] = useState(models.fallbackModel ?? '');
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      await api(`/api/p/${projectId}/board/models`, { json: { defaultModel: def, fallbackModel: fallback } });
      onSaved();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };
  const globalFallback = models.globalFallbackModel;
  return (
    <dialog
      ref={dialog}
      className="dialog board-settings"
      onClose={onClose}
    >
      <h2>Настройки доски</h2>
      <div className="field">
        <span>Модель агентов по умолчанию</span>
        <div>
          <ModelPicker
            info={info}
            value={def}
            onChange={setDef}
            projectId={projectId}
            title="Модель агентов доски"
            defaultLabel={models.routerOn ? 'Авто (выбирает Grok)' : 'Claude Code по умолчанию'}
            defaultSub={models.routerOn ? 'по умолчанию: Grok читает каждую задачу и назначает модель' : 'без --model'}
            special={models.routerOn ? [DEFAULT_OPTION] : []}
          />
        </div>
        <p className="muted small">
          Действует на задачи без своей модели, с их следующего запуска. Своя модель задачи выбирается при создании и в
          диалоге запуска. Отдельной модели на фазу (Planning, Running, Review) нет: агент задачи — одна сессия на все фазы.
        </p>
      </div>
      <div className="field">
        <span>Пока Claude остановлен на 95 %</span>
        <div>
          <ModelPicker
            info={info}
            value={fallback}
            onChange={setFallback}
            projectId={projectId}
            title="Модель агентов на время остановки Claude"
            defaultLabel={globalFallback ? `Общая: ${modelName(globalFallback, info)}` : 'Ждать сброса'}
            defaultSub={
              globalFallback
                ? 'limits.claude.agtxFallbackModel в конфиге'
                : 'запасной нет: агенты Claude встанут до сброса окна'
            }
          />
        </div>
        <p className="muted small">
          Новые и продолженные агенты, которым досталась модель Claude, запускаются на этой модели. Агент, который уже
          работает, остаётся на своей модели.
          {models.claudeStopped && ' Сейчас Claude остановлен.'}
        </p>
      </div>
      {error && <div className="banner error">{error}</div>}
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          Отмена
        </button>
        <button
          className="btn primary"
          disabled={saving}
          onClick={() => void save()}
        >
          Сохранить
        </button>
      </div>
    </dialog>
  );
}

/** Запуск агента задачи: модель (своя, доски или решение Grok) и возможность её сменить. */
export function StartDialog({
  projectId,
  task,
  label,
  info,
  routerOn,
  onClose,
  onStart,
}: {
  projectId: string;
  task: AgtxTask;
  label: string;
  info: ModelsInfo | null;
  routerOn: boolean;
  onClose: () => void;
  onStart: (model: string) => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [model, setModel] = useState(task.modelOverride ?? '');
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const auto = model === 'auto' || (!model && task.modelChoice === 'auto');
  return (
    <dialog
      ref={dialog}
      className="dialog start-dialog"
      onClose={onClose}
    >
      <h2>{label}: {task.title}</h2>
      <div className="field">
        <span>Модель агента</span>
        <div>
          <ModelPicker
            info={info}
            value={model}
            onChange={setModel}
            projectId={projectId}
            title="Модель агента задачи"
            defaultLabel={`Как у доски: ${modelName(task.modelOverride ? null : task.modelChoice, info)}`}
            defaultSub="модель агентов из настроек доски"
            special={routerOn ? [AUTO_OPTION, DEFAULT_OPTION] : [DEFAULT_OPTION]}
          />
        </div>
      </div>
      {auto && task.route && (
        <p className="small">
          <RouteText
            route={task.route}
            info={info}
          />
        </p>
      )}
      {auto && (
        <p className="muted small">
          Если с решения задача изменилась или Claude остановили на 95 %, Grok решит заново перед запуском.
        </p>
      )}
      {!auto && model && (
        <p className="muted small">
          Запустится на <ModelTag
            id={model}
            info={info}
          />
        </p>
      )}
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          Отмена
        </button>
        <button
          className="btn primary"
          onClick={() => onStart(model)}
        >
          <Icon name="send" /> Запустить
        </button>
      </div>
    </dialog>
  );
}
