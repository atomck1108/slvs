import { memo, useEffect, useState } from 'react';
import { toolsTiming } from '../../chatTime.ts';
import { formatDuration } from '../../format.ts';
import { subagentDurationMs, subagentState, subagentSummary, subagentTitle } from '../../subagents.ts';
import { groupHeadline, groupStatus, soleTool, toolBrief, type ChatUnit, type SubagentUnit } from '../../toolBrief.ts';
import { t, tMap, useLang } from '../../i18n/index.ts';
import { Icon } from '../Icon.tsx';
import { ChatItemView } from './ChatItemView.tsx';
import { type Answer, TimeStamp } from './basics.tsx';
import { ReadThumbs } from './media.tsx';
import { OpenDetails, useOpen } from './openState.tsx';
import { StatusIcon, ToolItem, ToolBody } from './tools.tsx';

/**
 * Подряд идущие вызовы инструментов одной строкой: «Выполнено 4 команды, прочитано 2 файла».
 * Клик раскрывает список кратких подписей, клик по подписи — полный ввод и вывод.
 * Свёрнута по умолчанию (и с ошибкой — её видно по значку); раскрытая пользователем не сворачивается сама.
 */
export const ToolGroup = memo(
  function ToolGroup({ unit, answer }: { unit: Extract<ChatUnit, { kind: 'tools' }>; answer: Answer }) {
    useLang();
    const st = groupStatus(unit.tools);
    const [expanded, toggle] = useOpen(unit.id);
    const headline = groupHeadline(unit.tools);
    const current = st === 'running' && unit.tools.length > 1 ? unit.tools.filter((t) => t.status === 'running').pop() : undefined;
    const timing = toolsTiming(unit.tools);
    // Один вызов: заголовок группы и есть его строка, раскрытие — сразу ввод и результат, без повтора строки.
    const single = soleTool(unit);
    return (
      <div className={`tool-group ${st}`}>
        <button
          className="tool-group-head"
          onClick={toggle}
          aria-expanded={expanded}
          title={t(expanded ? 'chat.group.collapse' : 'chat.group.expand', { n: unit.tools.length })}
        >
          <StatusIcon status={st} />
          <span className="tool-group-title">
            {headline}
            {current && <span className="muted"> · {toolBrief(current.name, current.input, current.result).text}</span>}
          </span>
          <TimeStamp ts={timing.start}>
            {timing.durationMs !== null && ` · ${timing.durationMs < 1000 ? t('chat.group.lessThanSecond') : formatDuration(timing.durationMs)}`}
          </TimeStamp>
          <Icon
            name={expanded ? 'chevronDown' : 'chevronRight'}
            size={13}
          />
        </button>
        <ReadThumbs tools={unit.tools} />
        {expanded && single && <ToolBody item={single} />}
        {expanded && !single && (
          <div className="tool-group-body">
            {unit.items.map((item) =>
              item.kind === 'tool' ? (
                <ToolItem
                  key={item.id}
                  item={item}
                  compact
                />
              ) : (
                <ChatItemView
                  key={item.id}
                  item={item}
                  answer={answer}
                />
              ),
            )}
          </div>
        )}
      </div>
    );
  },
  (a, b) => a.answer === b.answer && a.unit.items.length === b.unit.items.length && a.unit.items.every((x, k) => x === b.unit.items[k]),
);

/** Текущее время с шагом `every` мс (0 — не тикает): живой счётчик идущего субагента. */
function useNow(every: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!every) return;
    setNow(Date.now());
    const t = setInterval(() => setNow(Date.now()), every);
    return () => clearInterval(t);
  }, [every]);
  return now;
}

const SUBAGENT_STATE = tMap({ running: 'chat.subagent.running', background: 'chat.subagent.background', ok: 'chat.subagent.ok', error: 'chat.subagent.error' });

/**
 * Вызов субагента (Task/Agent) карточкой: описание задачи, тип, модель, состояние, время (пока идёт — тикает)
 * и начало итога. Раскрытая — его собственная лента в том же виде, что основная; вложенные субагенты — карточками.
 */
export const SubagentCard = memo(
  function SubagentCard({ unit, answer }: { unit: SubagentUnit; answer: Answer }) {
    useLang();
    const { call, items } = unit;
    const state = subagentState(call, items);
    const [open, toggle] = useOpen(unit.id);
    const live =state === 'running' || state === 'background';
    const now = useNow(live ? 1000 : 0);
    const ms = subagentDurationMs(call, now);
    const { description, type, prompt } = subagentTitle(call);
    const summary = subagentSummary(call, items);
    const model = call?.subagent?.model;
    const tools = items.filter((i) => i.kind === 'tool').length;
    const label = state === 'error' && call?.status === 'denied' ? t('chat.subagent.denied') : SUBAGENT_STATE[state];
    return (
      <div className={`subagent ${state}`}>
        <button
          className="subagent-head"
          onClick={toggle}
          aria-expanded={open}
          title={t(open ? 'chat.subagent.collapse' : 'chat.subagent.expand')}
        >
          <StatusIcon status={live ? 'running' : state} />
          <span className="subagent-main">
            <span className="subagent-title">{description}</span>
            <span className="subagent-meta">
              {type && <span className="subagent-chip">{type}</span>}
              {model && <span className="subagent-chip model">{model}</span>}
              <span className={`subagent-state ${state}`}>{label}</span>
              {ms !== null && <span className="subagent-time">{ms < 1000 ? t('chat.group.lessThanSecond') : formatDuration(ms)}</span>}
              {tools > 0 && (
                <span className="muted">
                  {t('chat.subagent.calls', { n: tools })}
                </span>
              )}
            </span>
            {summary && <span className="subagent-summary">{summary}</span>}
          </span>
          <Icon
            name={open ? 'chevronDown' : 'chevronRight'}
            size={13}
          />
        </button>
        {open && (
          <div className="subagent-body">
            {prompt && (
              <OpenDetails
                id={`${unit.id}:prompt`}
                className="subagent-prompt"
                summary={t('chat.subagent.task')}
              >
                <div>{prompt}</div>
              </OpenDetails>
            )}
            {unit.units.length > 0 ? (
              <ChatUnits
                units={unit.units}
                answer={answer}
              />
            ) : (
              <p className="muted small">{live ? t('chat.subagent.starting') : t('chat.subagent.notSaved')}</p>
            )}
            {call && (call.status === 'error' || call.status === 'denied') && call.result && <pre className="code-block result">{call.result}</pre>}
          </div>
        )}
      </div>
    );
  },
  (a, b) => a.answer === b.answer && a.unit.call === b.unit.call && a.unit.items.length === b.unit.items.length && a.unit.items.every((x, k) => x === b.unit.items[k]),
);

/** Лента из готовых блоков (внутри карточки субагента): группы инструментов, карточки, элементы. */
export function ChatUnits({ units, answer }: { units: ChatUnit[]; answer: Answer }) {
  return (
    <>
      {units.map((unit) =>
        unit.kind === 'tools' ? (
          <ToolGroup
            key={unit.id}
            unit={unit}
            answer={answer}
          />
        ) : unit.kind === 'subagent' ? (
          <SubagentCard
            key={unit.id}
            unit={unit}
            answer={answer}
          />
        ) : (
          <ChatItemView
            key={unit.item.id}
            item={unit.item}
            answer={answer}
          />
        ),
      )}
    </>
  );
}
