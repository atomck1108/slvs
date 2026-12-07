// Модель агента: метка модели, решение маршрутизатора и блок модели на карточке.
import type { AgtxTask, ModelsInfo, RouterDecision } from '../../../../shared/types.ts';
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
        {who}: не выбрал — {route.reason || route.error}
      </span>
    );
  }
  return (
    <span className="route-text">
      {who}: <strong>{modelName(route.model, info)}</strong> — {route.reason}
      {route.refusalRiskClaude && route.refusalRiskClaude !== 'low' && (
        <span className="route-risk">Claude может отказаться: {route.refusalRiskClaude === 'high' ? 'вероятно' : 'возможно'}</span>
      )}
    </span>
  );
}

/** Модель агента на карточке: с какой запущен и с какой запустится. */
export function CardModel({ t, info, onReroute, busy }: { t: AgtxTask; info: ModelsInfo | null; onReroute: () => void; busy: boolean }) {
  if (t.agent && t.agent !== 'claude') return null; // обёртка модели — только у агента Claude
  const launched = t.launchedModel !== undefined && t.launchedModel !== null;
  const auto = t.modelChoice === 'auto';
  const sourceText: Record<string, string> = {
    task: 'своя',
    project: 'доски',
    router: 'Grok',
    fallback: 'запасная: Claude остановлен',
  };
  return (
    <div className="board-card-model">
      {launched && (
        <div className="muted small">
          Агент запущен на <ModelTag
            id={t.launchedModel || null}
            info={info}
          />
        </div>
      )}
      <div className="small">
        {launched ? 'Следующий запуск: ' : 'Модель: '}
        <ModelTag
          id={t.model ?? null}
          info={info}
        />
        {t.modelSource && <span className="muted"> · {sourceText[t.modelSource] ?? t.modelSource}</span>}
        {auto && !launched && (
          <button
            className="link-btn"
            disabled={busy}
            title="Спросить маршрутизатор заново"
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
      {auto && !t.route && !launched && <div className="muted small">Grok читает задачу…</div>}
    </div>
  );
}
