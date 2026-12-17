// Плашки над полем ввода: сессия закрыта, секретный файл и MCP на одобрение, перезапуск MCP, оборванный ход; связь, зависание, лимиты, петля.
import type { DeskContextValue } from '../../desk.ts';
import type { ChatItem, SessionState } from '../../../../shared/types.ts';
import { McpPendingBar, McpRestartBar } from '../ProjectMcp.tsx';
import { SecretBars } from '../SecretBars.tsx';
import { ExhaustedBar, LoopBar, StallBar } from '../SessionDiag.tsx';
import type { useModels } from '../ModelPicker.tsx';
import { t } from '../../i18n/index.ts';

type Notify = DeskContextValue['notify'];

/** Закрытая сессия, перезапуск MCP проекта и «Продолжить» после оборванного хода. */
export function SessionBars(p: {
  projectId: string;
  /** Состояние, если лента относится к открытой сессии. */
  state: SessionState | null;
  mine: boolean;
  ended: boolean;
  canContinue: boolean;
  onResume: (sdkSessionId: string | undefined) => void;
  onRestarted: (id: string) => void;
  onContinue: () => void;
}) {
  const { state, ended } = p;
  const status = state?.status;
  return (
    <>
      {ended && state?.sdkSessionId && (
        <div className="ended-bar">
          {status === 'error' ? t('chat.bars.crashed') : t('chat.bars.closed')}
          <button
            className="btn small"
            onClick={() => p.onResume(state?.sdkSessionId ?? undefined)}
          >
            {t('chat.bars.continueChat')}
          </button>
        </div>
      )}

      <SecretBars projectId={p.projectId} />
      <McpPendingBar projectId={p.projectId} />
      {!ended && p.mine && (
        <McpRestartBar
          projectId={p.projectId}
          state={state}
          onRestarted={p.onRestarted}
        />
      )}
      {p.canContinue && !ended && (
        <div className="ended-bar continue-bar">
          {t('chat.bars.turnBroken')}
          <button
            className="btn small primary"
            onClick={p.onContinue}
          >
            {t('chat.bars.continue')}
          </button>
        </div>
      )}
    </>
  );
}

/** Связь с сервером, зависший ход, исчерпанные лимиты и петля — пока сессия жива. */
export function HealthBars(p: {
  projectId: string;
  selected: string | null;
  state: SessionState | null;
  items: ChatItem[];
  lastEventAt: number;
  mine: boolean;
  ended: boolean;
  reviving: boolean;
  reconnecting: boolean;
  agent: string;
  models: ReturnType<typeof useModels>['data'];
  compact: boolean;
  onLog: () => void;
  onNotify: Notify;
}) {
  const { selected, state, ended } = p;
  const live = p.mine && !ended;
  return (
    <>
      {(p.reviving || (p.reconnecting && !ended)) && (
        <div
          className="stall-bar silent link-bar"
          role="status"
        >
          {p.reviving ? t('chat.bars.reviving') : t('chat.bars.reconnecting')}
        </div>
      )}
      {selected && state && live && (
        <StallBar
          sessionId={selected}
          state={state}
          items={p.items}
          lastEventAt={p.lastEventAt}
          agent={p.agent}
          models={p.models}
          projectId={p.projectId}
          onLog={p.onLog}
          onNotify={p.onNotify}
          compact={p.compact}
        />
      )}
      {selected && state && live && (
        <ExhaustedBar
          sessionId={selected}
          state={state}
          models={p.models}
          projectId={p.projectId}
          onNotify={p.onNotify}
          compact={p.compact}
        />
      )}
      {selected && state && live && (
        <LoopBar
          sessionId={selected}
          state={state}
          models={p.models}
          projectId={p.projectId}
          onLog={p.onLog}
          onNotify={p.onNotify}
          compact={p.compact}
        />
      )}
    </>
  );
}
