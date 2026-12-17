import { useRef } from 'react';
import { useCheckPop } from '../../fx.ts';
import { useOpen } from './openState.tsx';
import type { ChatItem } from '../../../../shared/types.ts';
import { shortPath, useDesk } from '../../desk.ts';
import { inputNote, toolBrief, type GroupStatus } from '../../toolBrief.ts';
import { t } from '../../i18n/index.ts';
import { Icon } from '../Icon.tsx';
import { TimeStamp } from './basics.tsx';
import { str, obj, toolSummary, toolLabel, clipLines } from './toolText.ts';

/** Содержимое вызова: команда, дифф правки, список задач или JSON. `shown` — пояснение, уже показанное выше (в запросе разрешения). */
export function ToolInput({ name, input, shown }: { name: string; input: unknown; shown?: string | null }) {
  const { status } = useDesk();
  const i = obj(input);
  if (input === null || input === undefined) return null;
  if (name === 'Bash' || name === 'PowerShell') {
    const note = inputNote(i.description, shown);
    return (
      <>
        {note && <div className="muted small">{note}</div>}
        <pre className="code-block">{str(i.command)}</pre>
      </>
    );
  }
  if (name === 'Edit') {
    return (
      <>
        <div className="muted small">{shortPath(str(i.file_path), status)}</div>
        <pre className="code-block diff">
          {clipLines(str(i.old_string), 30)
            .split('\n')
            .map((l, k) => (
              <div
                key={`o${k}`}
                className="del"
              >
                - {l}
              </div>
            ))}
          {clipLines(str(i.new_string), 30)
            .split('\n')
            .map((l, k) => (
              <div
                key={`n${k}`}
                className="add"
              >
                + {l}
              </div>
            ))}
        </pre>
      </>
    );
  }
  if (name === 'Write') {
    return (
      <>
        <div className="muted small">{shortPath(str(i.file_path), status)}</div>
        <pre className="code-block">{clipLines(str(i.content), 40)}</pre>
      </>
    );
  }
  if (name === 'TodoWrite' && Array.isArray(i.todos)) {
    return (
      <ul className="todos">
        {(i.todos as Record<string, unknown>[]).map((t, k) => (
          <li
            key={k}
            className={str(t.status)}
          >
            {t.status === 'completed' ? '☑' : t.status === 'in_progress' ? '◐' : '☐'} {str(t.content)}
          </li>
        ))}
      </ul>
    );
  }
  const json = JSON.stringify(input, null, 2);
  return <pre className="code-block">{json.length > 4000 ? `${json.slice(0, 4000)}\n…` : json}</pre>;
}

export function StatusIcon({ status }: { status: GroupStatus | 'denied' }) {
  // Спиннер сменился галочкой — она щёлкает (fx.ts); пришедшая готовой из истории — нет.
  const ref = useRef<HTMLSpanElement>(null);
  useCheckPop(ref, status === 'ok');
  return (
    <span
      className="tool-status"
      ref={ref}
    >
      {status === 'running' ? (
        <span className="spinner small" />
      ) : status === 'ok' ? (
        <Icon
          name="check"
          size={13}
        />
      ) : (
        <Icon
          name="x"
          size={13}
        />
      )}
    </span>
  );
}

/** Вызов инструмента. `compact` — краткая подпись («Прочитан файл app.tsx») вместо имени и сырого ввода. */
export function ToolItem({ item, compact = false }: { item: Extract<ChatItem, { kind: 'tool' }>; compact?: boolean }) {
  const { status } = useDesk();
  const [open, toggle] = useOpen(item.id);
  const summary = compact ? '' : toolSummary(item.name, item.input, (p) => shortPath(p, status));
  return (
    <div className={`tool ${item.status}${compact ? ' compact' : ''}`}>
      <button
        className="tool-head"
        onClick={toggle}
        aria-expanded={open}
      >
        <StatusIcon status={item.status} />
        {compact ? (
          <span
            className="tool-brief"
            title={item.name}
          >
            {toolBrief(item.name, item.input, item.result).text}
          </span>
        ) : (
          <>
            <span className="tool-name">{toolLabel(item.name)}</span>
            <span className="tool-summary">{summary}</span>
            <TimeStamp ts={item.ts} />
          </>
        )}
        <Icon
          name={open ? 'chevronDown' : 'chevronRight'}
          size={13}
        />
      </button>
      {open && <ToolBody item={item} />}
    </div>
  );
}

/** Ввод и результат вызова — раскрытый вызов или группа из одного вызова. */
export function ToolBody({ item }: { item: Extract<ChatItem, { kind: 'tool' }> }) {
  return (
    <div className="tool-body">
      <ToolInput
        name={item.name}
        input={item.input}
      />
      {item.result !== null && (
        <>
          <div className="tool-result-label">{item.status === 'denied' ? t('chat.tool.denied') : t('chat.tool.result')}</div>
          <pre className="code-block result">{item.result || t('chat.tool.empty')}</pre>
        </>
      )}
    </div>
  );
}
