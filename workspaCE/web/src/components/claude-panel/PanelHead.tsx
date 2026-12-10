// Шапка панели Claude: имя чата, статус, кнопки сессии, меню «⋯» и строка управления (план, «Куратор»,
// режим, модель). Телефон: строка шапки и ящик под ней — слой поверх ленты.
import type { PermissionModeName, SessionState } from '../../../../shared/types.ts';
import { MODE_SHORT, SELECTABLE_MODES, modeLabel } from '../../format.ts';
import { canFullscreen } from '../../fullscreen.ts';
import { AgentPlan } from '../AgentPlan.tsx';
import { t, tMap, useLang } from '../../i18n/index.ts';
import { Icon } from '../Icon.tsx';
import { AUTO_OPTION, ModelPicker, shortModel, useModels } from '../ModelPicker.tsx';
import type { ClearKind } from './chatRoles.ts';
import { setReadingMode } from './layout.ts';
import { McpChip } from './McpChip.tsx';

const STATUS_TEXT: Record<SessionState['status'], string> = tMap({
  starting: 'chat.head.status.starting',
  idle: 'chat.head.status.idle',
  running: 'chat.head.status.running',
  waiting: 'chat.head.status.waiting',
  closed: 'chat.head.status.closed',
  error: 'common.error',
});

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
  useLang();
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
          title={`${t('chat.head.sessionModel', { model: sessionModel })}${reported ? `\n${t('chat.head.reportedAs', { model: reported })}` : ''}${state?.launchModel ? `\n${t('chat.head.launchedOn', { model: state.launchModel })}` : ''}${mismatch ? `\n⚠ ${mismatch}` : ''}`}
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
              ? t('chat.head.lockedTitle')
              : t('chat.head.lockTitle')
          }
        >
          {p.modelLocked ? t('chat.head.locked') : t('chat.head.lock')}
        </button>
      )}
      {state && state.mcp.length > 0 && <McpChip servers={state.mcp} />}
      {boardMode && (
        <button
          className="icon-btn wide-only"
          onClick={p.onKnowledge}
          title={t('chat.head.knowledgeTitle')}
          aria-label={t('chat.dialog.knowledge')}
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
            ? t('chat.head.verboseOnTitle')
            : t('chat.head.verboseOffTitle')
        }
        aria-label={t('chat.head.verbose')}
      >
        <Icon name="terminal" />
      </button>
      {selected && (
        <button
          className="icon-btn wide-only"
          onClick={p.onLog}
          title={t('chat.head.logTitle')}
          aria-label={t('chat.head.log')}
        >
          <Icon name="history" />
        </button>
      )}
      {/* На телефоне сюда же уходят знания, подробные инструменты и журнал: иначе шапка не влезает в строку. */}
      {(boardMode || selected) && (
        <details className={`bc-more claude-more${selected && !ended ? '' : ' narrow-only'}`}>
          <summary
            className="icon-btn"
            title={t('chat.head.moreTitle')}
            aria-label={t('common.more')}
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
                {t('chat.dialog.knowledge')}
              </button>
            )}
            <button
              className="menu-item narrow-only"
              onClick={() => p.onVerbose(!verboseTools)}
              aria-pressed={verboseTools}
            >
              {verboseTools ? '✓ ' : ''}{t('chat.head.verbose')}
            </button>
            {selected && (
              <button
                className="menu-item narrow-only"
                onClick={p.onLog}
              >
                {t('chat.head.log')}
              </button>
            )}
            {p.clearKind && selected && (
              <button
                className="menu-item"
                onClick={p.onClear}
              >
                🧹 {t('chat.head.clear')}
              </button>
            )}
            <a
              className="menu-item"
              href="#/p/_chats/settings"
              title={t('chat.head.allChatsTitle')}
            >
              ☰ {t('chat.head.allChats')}
            </a>
            {selected && !ended && (
              <button
                className="menu-item danger"
                onClick={p.onEnd}
              >
                {t('chat.head.end')}
              </button>
            )}
          </div>
        </details>
      )}
      {!narrow && statusBadge}
      <button
        className="icon-btn panel-close"
        onClick={p.onClose}
        title={t('chat.head.hidePanel')}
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
            aria-label={t('common.back')}
            title={t('common.back')}
          >
            <Icon name="back" />
          </button>
          <span
            className={`claude-mark agent-${p.route ?? p.family}`}
            title={p.agentModel ? t('chat.head.model', { model: p.agentModel }) : t('chat.head.defaultModel')}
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
                aria-label={p.fullscreen ? t('chat.head.exitFullscreen') : t('chat.head.fullscreen')}
                title={p.fullscreen ? t('chat.head.exitFullscreen') : t('chat.head.fullscreenTitle')}
              >
                <Icon name={p.fullscreen ? 'shrink' : 'expand'} />
              </button>
            )}
            <button
              className={`icon-btn drawer-btn${p.drawerOpen ? ' on' : ''}${mismatch ? ' warn' : ''}`}
              onClick={p.onToggleDrawer}
              aria-expanded={p.drawerOpen}
              aria-label={p.drawerOpen ? t('chat.head.hideSettings') : t('chat.head.settings')}
              title={mismatch ? `${t('chat.head.settings')}\n⚠ ${mismatch}` : t('chat.head.settingsTitle')}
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
                title={t('chat.head.curatorTitle')}
                aria-label={t('chat.roles.curator')}
              >
                ★<span className="curator-label"> {t('chat.roles.curator')}</span>
              </button>
            )}
            <select
              className="select small mode-select"
              value={p.mode}
              onChange={(e) => p.onMode(e.target.value as PermissionModeName | '')}
              title={`${t('chat.head.mode')}${state?.permissionMode ? ` (${t('chat.head.modeNow', { mode: modeLabel(state.permissionMode) })})` : ''}`}
              aria-label={t('chat.head.mode')}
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
              title={selected && !ended ? t('chat.head.modelNextTurn') : t('chat.head.modelNewSession')}
            />
          </div>
        </div>
      </div>
    </div>
  );
}
