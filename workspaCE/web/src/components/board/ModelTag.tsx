// Модель агента: метка модели, решение маршрутизатора и блок модели на карточке.
import type { AgtxTask, ModelsInfo, RouterDecision } from '../../../../shared/types.ts';
import { t as tr } from '../../i18n/index.ts';
import { Icon } from '../Icon.tsx';
import { ProviderChip, guessProvider, shortModel } from '../ModelPicker.tsx';
import { modelName } from './labels.ts';

export function ModelTag({ id, info }: { id: string | null | undefined; info: ModelsInfo | null }) {
  const provider = id && id !== 'auto' && id !== 'default' ? (info?.models.find((m) => m.id === id)?.provider ?? guessProvider(id)) : null;
  return (
    <span className="model-tag">
      <span className="model-tag-name">{modelName(id, info).replace(provider ? new RegExp(`^${provider}/`) : /^$/, '')}</span>
      {provider ? <ProviderChip provider={provider} /> : id !== 'auto' && <ProviderChip provider="claude" />}
    </span>
  );
}

/** Строка решения маршрутизатора: «Grok: gpt-5 — причина». */
export function RouteText({ route, info }: { route: RouterDecision; info: ModelsInfo | null }) {
  const who = route.router ? shortModel(route.router, info?.models).replace(/^(xai|grok)\//, '') : 'Grok';
  if (route.fallback || !route.model) {
    return (
      <span className="route-text warn">
        {tr('board.model.notChosen', { who, reason: route.reason || route.error || '' })}
      </span>
    );
  }
  return (
    <span className="route-text">
      {who}: <strong>{modelName(route.model, info)}</strong> — {route.reason}
      {route.refusalRiskClaude && route.refusalRiskClaude !== 'low' && (
        <span className="route-risk">{tr('board.model.mayRefuse', { level: route.refusalRiskClaude === 'high' ? tr('board.model.likely') : tr('board.model.possibly') })}</span>
      )}
    </span>
  );
}

/** Уровни рассуждения (`--effort`); у моделей с вариантами уровня сервер берёт id варианта. */
export const EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'] as const;

/** Уровень рассуждения на карточке: свой или доски, как лёг на модель; выбор — со следующего запуска или фазы. */
function CardEffort({ t, board, busy, onEffort }: { t: AgtxTask; board: string | null | undefined; busy: boolean; onEffort?: (level: string) => void }) {
  return (
    <div className="small">
      {tr('board.model.effort')}:{' '}
      {onEffort ? (
        <select
          value={t.effort ?? ''}
          disabled={busy}
          title={tr('board.model.effortTitle')}
          onChange={(e) => onEffort(e.target.value)}
        >
          <option value="">{board ? tr('board.model.effortBoardWith', { level: board }) : tr('board.model.effortBoard')}</option>
          {EFFORTS.map((l) => (
            <option
              key={l}
              value={l}
            >
              {l}
            </option>
          ))}
        </select>
      ) : (
        <span>{t.effort ?? board ?? 'high'}</span>
      )}
      {t.effortNote && <span className="muted"> · {t.effortNote}</span>}
    </div>
  );
}

/** Модель агента на карточке: с какой запущен и с какой запустится. */
export function CardModel({
  t,
  info,
  onReroute,
  busy,
  boardEffort,
  onEffort,
}: {
  t: AgtxTask;
  info: ModelsInfo | null;
  onReroute: () => void;
  busy: boolean;
  boardEffort?: string | null;
  onEffort?: (level: string) => void;
}) {
  if (t.agent && t.agent !== 'claude') return null; // обёртка модели — только у агента Claude
  const launched = t.launchedModel !== undefined && t.launchedModel !== null;
  const auto = t.modelChoice === 'auto';
  const sourceText: Record<string, string> = {
    task: tr('board.model.source.task'),
    project: tr('board.model.source.project'),
    router: 'Grok',
    fallback: tr('board.model.source.fallback'),
  };
  return (
    <div className="board-card-model">
      {launched && (
        <div className="muted small">
          {tr('board.model.launchedOn')} <ModelTag
            id={t.launchedModel || null}
            info={info}
          />
        </div>
      )}
      <div className="small">
        {launched ? tr('board.model.nextLaunch') : tr('board.model.model')}{' '}
        <ModelTag
          id={t.model ?? null}
          info={info}
        />
        {t.modelSource && <span className="muted"> · {sourceText[t.modelSource] ?? t.modelSource}</span>}
        {auto && !launched && (
          <button
            className="link-btn"
            disabled={busy}
            title={tr('board.model.reroute')}
            onClick={onReroute}
          >
            <Icon
              name="refresh"
              size={12}
            />
          </button>
        )}
      </div>
      {auto && t.route && (
        <div className="small">
          <RouteText
            route={t.route}
            info={info}
          />
        </div>
      )}
      {auto && !t.route && !launched && <div className="muted small">{tr('board.model.grokReading')}</div>}
      <CardEffort
        t={t}
        board={boardEffort}
        busy={busy}
        onEffort={onEffort}
      />
    </div>
  );
}
