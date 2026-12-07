// Шапка панели Claude: имя чата, статус, кнопки сессии, меню «⋯» и строка управления (план, «Куратор»,
// режим, модель). Телефон: строка шапки и ящик под ней — слой поверх ленты.
import type { PermissionModeName, SessionState } from '../../../../shared/types.ts';
import { MODE_SHORT, SELECTABLE_MODES, modeLabel } from '../../format.ts';
import { canFullscreen } from '../../fullscreen.ts';
import { AgentPlan } from '../AgentPlan.tsx';
import { Icon } from '../Icon.tsx';
import { AUTO_OPTION, ModelPicker, shortModel, useModels } from '../ModelPicker.tsx';
import type { ClearKind } from './chatRoles.ts';
import { setReadingMode } from './layout.ts';
import { McpChip } from './McpChip.tsx';

const STATUS_TEXT: Record<SessionState['status'], string> = {
  starting: 'Запускается',
  idle: 'Готов',
  running: 'Работает',
  waiting: 'Ждёт решения',
  closed: 'Закрыта',
  error: 'Ошибка',
};

export interface PanelHeadProps {
  projectId: string;
  /** Состояние открытой сессии (null — нет сессии или лента ещё не пришла). */
  state: SessionState | null;
  selected: string | null;
  ended: boolean;
  models: ReturnType<typeof useModels>['data'];
  sessionModel: string | null;
  /** Модель, которой показывается подпись «кто отвечает». */
  agentModel: string | null;
  agent: string;
  family: string;
  route: string | null | undefined;
  mismatch: string | null;
  title: string;
  sub: string;
  boardMode: boolean;
  planTaskId: string | null;
  chatPlan: string | null;
  curatorButton: boolean;
  clearKind: ClearKind | null;
  narrow: boolean;
  drawerOpen: boolean;
  fullscreen: boolean;
  modelLocked: boolean;
  verboseTools: boolean;
  mode: PermissionModeName | '';
  model: string;
  onToggleDrawer: () => void;
  onToggleFs: () => void;
  onToggleLock: () => void;
  onVerbose: (on: boolean) => void;
  onKnowledge: () => void;
  onLog: () => void;
  onClear: () => void;
  onEnd: () => void;
  onCurator: () => void;
  onMode: (m: PermissionModeName | '') => void;
  onModel: (m: string) => void;
  onClose: () => void;
}

export function PanelHead(p: PanelHeadProps) {
  const { state, selected, ended, sessionModel, mismatch, boardMode, narrow, verboseTools } = p;
  const status = state?.status;
  const reported = state?.reportedModel;
  const statusBadge = state && (
    <span
      className={`status-badge ${status}`}
      title={sessionModel ?? ''}
    >
      {(status === 'running' || status === 'waiting') && <span className="pulse" />}
      {STATUS_TEXT[status ?? 'idle']}
    </span>
  );
  const tools = (
    <div className="claude-tools">
      {sessionModel && (
        <span
          className={`model-chip${mismatch ? ' mcp-bad' : ''}`}
          title={`Модель сессии: ${sessionModel}${reported ? `\nПровайдер отвечает как: ${reported}` : ''}${state?.launchModel ? `\nПроцесс CLI запущен на: ${state.launchModel}` : ''}${mismatch ? `\n⚠ ${mismatch}` : ''}`}
        >
          {mismatch ? '⚠ ' : ''}
          {shortModel(sessionModel, p.models?.models)}
        </span>
      )}
      {sessionModel && selected && !ended && (
        <button
          className={`icon-btn model-lock${p.modelLocked ? ' on' : ''}`}
          onClick={p.onToggleLock}
          aria-pressed={p.modelLocked}
          title={
            p.modelLocked
              ? 'Модель закреплена: сама не возвращается и не меняется (кроме сбоя провайдера). Нажмите, чтобы снять.'
              : 'Закрепить модель: без автоматических возвратов после переключения'
          }
        >
          {p.modelLocked ? 'закреплена' : 'закрепить'}
        </button>
      )}
      {state && state.mcp.length > 0 && <McpChip servers={state.mcp} />}
      {boardMode && (
        <button
          className="icon-btn wide-only"
          onClick={p.onKnowledge}
          title="Знания проекта: инструкции и файлы для куратора и агентов"
          aria-label="Знания проекта"
        >
          <Icon name="note" />
        </button>
      )}
      <button
        className={`icon-btn wide-only${verboseTools ? ' on' : ''}`}
        onClick={() => p.onVerbose(!verboseTools)}
        aria-pressed={verboseTools}
        title={
          verboseTools
            ? 'Подробно показывать инструменты: включено — каждый вызов отдельной строкой. Нажмите, чтобы сворачивать в краткие группы'
            : 'Подробно показывать инструменты: выключено — вызовы свёрнуты в краткие группы. Нажмите, чтобы показывать каждый'
        }
        aria-label="Подробно показывать инструменты"
      >
        <Icon name="terminal" />
      </button>
      {selected && (
        <button
          className="icon-btn wide-only"
          onClick={p.onLog}
          title="Журнал сессии: запуск CLI, события, повторы, stderr, время ходов"
          aria-label="Журнал сессии"
        >
          <Icon name="history" />
        </button>
      )}
      {/* На телефоне сюда же уходят знания, подробные инструменты и журнал: иначе шапка не влезает в строку. */}
      {(boardMode || selected) && (
        <details className={`bc-more claude-more${selected && !ended ? '' : ' narrow-only'}`}>
          <summary
            className="icon-btn"
            title="Ещё действия с сессией"
            aria-label="Ещё"
          >
            ⋯
          </summary>
          <div
            className="bc-menu"
            onClick={(e) => {
              if ((e.target as Element).closest('.menu-item')) (e.currentTarget.parentElement as HTMLDetailsElement).open = false;
            }}
          >
            {boardMode && (
              <button
                className="menu-item narrow-only"
                onClick={p.onKnowledge}
              >
                Знания проекта
              </button>
            )}
            <button
              className="menu-item narrow-only"
              onClick={() => p.onVerbose(!verboseTools)}
              aria-pressed={verboseTools}
            >
              {verboseTools ? '✓ ' : ''}Подробно показывать инструменты
            </button>
            {selected && (
              <button
                className="menu-item narrow-only"
                onClick={p.onLog}
              >
                Журнал сессии
              </button>
            )}
            {p.clearKind && selected && (
              <button
                className="menu-item"
                onClick={p.onClear}
              >
                🧹 Очистить историю…
              </button>
            )}
            <a
              className="menu-item"
              href="#/p/_chats/settings"
              title="Все чаты проекта: открыть, прочитать, удалить"
            >
              ☰ Все чаты (настройки)
            </a>
            {selected && !ended && (
              <button
                className="menu-item danger"
                onClick={p.onEnd}
              >
                Завершить сессию…
              </button>
            )}
          </div>
        </details>
      )}
      {!narrow && statusBadge}
      <button
        className="icon-btn panel-close"
        onClick={p.onClose}
        title="Скрыть панель"
      >
        <Icon name="panel" />
      </button>
    </div>
  );

  return (
    // Телефон: вся шапка (.claude-top: строка «назад · имя · статус · ящик» и под ней ящик .claude-drawer —
    // кнопки, «к куратору», план и строка чата, открывается кнопкой строки) — слой поверх ленты, прячется
    // сдвигом (лента не меняет размер). ПК: обе обёртки — display: contents.
    <div className="claude-top">
      <header
        className="claude-head"
        // Телефон: шапка свёрнута на время чтения — нажатие по ней возвращает кнопки.
        onClick={(e) => setReadingMode(e.currentTarget.closest('.claude'), false)}
      >
        <div className="claude-title">
          {/* Телефон: чат на весь экран, назад — к странице. */}
          <button
            className="icon-btn panel-back"
            onClick={p.onClose}
            aria-label="Назад"
            title="Назад"
          >
            <Icon name="back" />
          </button>
          <span
            className={`claude-mark agent-${p.route ?? p.family}`}
            title={p.agentModel ? `Модель: ${p.agentModel}` : 'Модель Claude Code по умолчанию'}
          >
            {p.family === 'claude' ? <Icon name="claude" /> : <span className="agent-letter">{p.agent.slice(0, 1)}</span>}
          </span>
          <div>
            <strong>{p.title}</strong>
            <div className="muted small ellipsis">{p.sub}</div>
          </div>
        </div>
        {narrow ? (
          <>
            {statusBadge}
            {(p.fullscreen || canFullscreen()) && (
              <button
                className={`icon-btn fs-btn${p.fullscreen ? ' on' : ''}`}
                onClick={p.onToggleFs}
                aria-pressed={p.fullscreen}
                aria-label={p.fullscreen ? 'Выйти из полного экрана' : 'Полный экран'}
                title={p.fullscreen ? 'Выйти из полного экрана' : 'Полный экран: спрятать адресную строку и системную панель (свайп от края их покажет)'}
              >
                <Icon name={p.fullscreen ? 'shrink' : 'expand'} />
              </button>
            )}
            <button
              className={`icon-btn drawer-btn${p.drawerOpen ? ' on' : ''}${mismatch ? ' warn' : ''}`}
              onClick={p.onToggleDrawer}
              aria-expanded={p.drawerOpen}
              aria-label={p.drawerOpen ? 'Скрыть настройки чата' : 'Настройки чата'}
              title={mismatch ? `Настройки чата\n⚠ ${mismatch}` : 'Настройки чата: модель, режим, план, другие чаты'}
            >
              <Icon name="settings" />
            </button>
          </>
        ) : (
          tools
        )}
      </header>
      <div className={`claude-drawer${p.drawerOpen ? ' open' : ''}`}>
        {narrow && tools}
        {/* Одна строка управления над лентой: план и контекст (сжатие, пауза), «Куратор» из чата задачи,
            режим и модель. Выбора чата нет: чат определяет место (страница задачи, кнопка «Чат»). */}
        <div className="claude-bar">
          {p.planTaskId ? (
            <AgentPlan
              projectId={p.projectId}
              taskId={p.planTaskId}
            />
          ) : boardMode && p.projectId ? (
            <AgentPlan
              projectId={p.projectId}
              taskId={null}
            />
          ) : p.chatPlan ? (
            <AgentPlan
              projectId={p.projectId}
              chatKey={p.chatPlan}
            />
          ) : (
            <span className="grow" />
          )}
          <div className="claude-ctrl">
            {p.curatorButton && (
              <button
                className="btn small ghost curator-btn"
                onClick={p.onCurator}
                title="Чат куратора проекта («назад» вернёт в этот чат задачи)"
                aria-label="Куратор"
              >
                ★<span className="curator-label"> Куратор</span>
              </button>
            )}
            <select
              className="select small mode-select"
              value={p.mode}
              onChange={(e) => p.onMode(e.target.value as PermissionModeName | '')}
              title={`Режим разрешений${state?.permissionMode ? ` (сейчас: ${modeLabel(state.permissionMode)})` : ''}`}
              aria-label="Режим разрешений"
            >
              {SELECTABLE_MODES.map((m) => (
                <option
                  key={m}
                  value={m}
                  title={modeLabel(m)}
                >
                  {MODE_SHORT[m]}
                </option>
              ))}
            </select>
            <ModelPicker
              info={p.models}
              value={selected && !ended && sessionModel ? sessionModel : p.model}
              onChange={p.onModel}
              projectId={p.projectId}
              special={[AUTO_OPTION]}
              title={selected && !ended ? 'Модель: смена действует со следующего хода' : 'Модель новой сессии'}
            />
          </div>
        </div>
      </div>
    </div>
  );
}
