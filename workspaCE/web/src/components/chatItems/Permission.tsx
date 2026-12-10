import { useState } from 'react';
import type { AskQuestion, ChatItem, PermissionAnswer } from '../../../../shared/types.ts';
import { useAgentName } from '../../agent.ts';
import { shortPath, useDesk } from '../../desk.ts';
import { t } from '../../i18n/index.ts';
import { Icon } from '../Icon.tsx';
import { Markdown } from '../Markdown.tsx';
import { type Answer, TimeStamp } from './basics.tsx';
import { str, obj, toolSummary, toolLabel } from './toolText.ts';
import { ToolInput } from './tools.tsx';

/** «Просит субагент …» у разрешения или вопроса субагента. */
function PermissionFrom({ name }: { name?: string }) {
  if (!name) return null;
  return (
    <div className="perm-from">
      <Icon
        name="claude"
        size={12}
      />{' '}
      {t('chat.perm.fromSubagent', { name })}
    </div>
  );
}

export function PermissionItem({ item, answer }: { item: Extract<ChatItem, { kind: 'permission' }>; answer: Answer }) {
  const { status } = useDesk();
  const agent = useAgentName();
  const [denyText, setDenyText] = useState('');
  const [showDeny, setShowDeny] = useState(false);
  const [busy, setBusy] = useState(false);

  const send = async (a: PermissionAnswer) => {
    setBusy(true);
    try {
      await answer(item.id, a);
    } finally {
      setBusy(false);
    }
  };

  if (item.status !== 'pending') {
    const label = { allowed: t('chat.perm.allowed'), denied: t('chat.perm.denied'), cancelled: t('chat.perm.cancelled') }[item.status];
    return (
      <div className={`perm-done ${item.status}`}>
        <Icon
          name={item.status === 'allowed' ? 'check' : 'x'}
          size={13}
        />
        {label}: {toolLabel(item.toolName)}{' '}
        <span className="muted">{toolSummary(item.toolName, item.input, (p) => shortPath(p, status))}</span>
        {item.subagent && <span className="muted"> · {t('chat.perm.subagent', { name: item.subagent })}</span>}
        <TimeStamp ts={item.ts} />
      </div>
    );
  }

  if (item.questions) {
    return (
      <>
        <PermissionFrom name={item.subagent} />
        <QuestionsCard
          questions={item.questions}
          send={send}
          busy={busy}
          ts={item.ts}
        />
      </>
    );
  }

  const isPlan = item.toolName === 'ExitPlanMode';
  const plan = isPlan ? str(obj(item.input).plan) : '';

  return (
    <div className="perm">
      <div className="perm-head">
        <Icon name="shield" />
        <strong>{isPlan ? t('chat.perm.proposesPlan', { agent }) : (item.title ?? t('chat.perm.allowTool', { tool: toolLabel(item.toolName) }))}</strong>
        <TimeStamp ts={item.ts} />
      </div>
      <PermissionFrom name={item.subagent} />
      {item.description && <p className="small">{item.description}</p>}
      {item.reason && <p className="muted small">{t('chat.perm.why', { reason: item.reason })}</p>}
      {isPlan ? (
        <Markdown
          text={plan || t('chat.perm.planEmpty')}
          className="plan"
        />
      ) : (
        <ToolInput
          name={item.toolName}
          input={item.input}
          shown={item.description}
        />
      )}
      {showDeny && (
        <textarea
          className="deny-text"
          value={denyText}
          onChange={(e) => setDenyText(e.target.value)}
          placeholder={isPlan ? t('chat.perm.planFeedback') : t('chat.perm.denyReason')}
          rows={2}
          autoFocus
        />
      )}
      {!isPlan && !showDeny && item.rememberLabel && item.rememberLabel.length > 0 && (
        <p className="muted small">{t('chat.perm.rememberHint', { list: item.rememberLabel.join(', ') })}</p>
      )}
      <div className="perm-actions">
        {showDeny ? (
          <>
            <button
              className="btn danger"
              disabled={busy}
              onClick={() => void send({ behavior: 'deny', message: denyText })}
            >
              {isPlan ? t('chat.perm.sendFeedback') : t('chat.perm.deny')}
            </button>
            <button
              className="btn ghost"
              onClick={() => setShowDeny(false)}
            >
              {t('common.back')}
            </button>
          </>
        ) : isPlan ? (
          <>
            <button
              className="btn primary"
              disabled={busy}
              onClick={() => void send({ behavior: 'allow', mode: 'default' })}
            >
              {t('chat.perm.approvePlan')}
            </button>
            <button
              className="btn"
              disabled={busy}
              onClick={() => void send({ behavior: 'allow', mode: 'acceptEdits' })}
            >
              {t('chat.perm.approveAcceptEdits')}
            </button>
            <button
              className="btn ghost"
              onClick={() => setShowDeny(true)}
            >
              {t('chat.perm.revisePlan')}
            </button>
          </>
        ) : (
          <>
            <button
              className={`btn ${item.defaultToNo ? '' : 'primary'}`}
              disabled={busy}
              onClick={() => void send({ behavior: 'allow' })}
            >
              {t('chat.perm.allow')}
            </button>
            {(item.rememberLabel?.length || item.canRemember) && (
              <button
                className="btn"
                disabled={busy}
                onClick={() => void send({ behavior: 'allow', remember: true })}
                title={
                  item.rememberLabel?.length
                    ? t('chat.perm.alwaysProject', { list: item.rememberLabel.join(', ') })
                    : t('chat.perm.alwaysSession')
                }
              >
                {t('chat.perm.always')}
              </button>
            )}
            <button
              className={`btn ${item.defaultToNo ? 'primary danger' : 'ghost'}`}
              autoFocus={item.defaultToNo}
              onClick={() => setShowDeny(true)}
            >
              {t('chat.perm.denyEllipsis')}
            </button>
          </>
        )}
      </div>
    </div>
  );
}

function QuestionsCard({
  questions,
  send,
  busy,
  ts,
}: {
  questions: AskQuestion[];
  send: (a: PermissionAnswer) => Promise<void>;
  busy: boolean;
  ts: string;
}) {
  const agent = useAgentName();
  const [picked, setPicked] = useState<Record<string, string[]>>({});
  const [custom, setCustom] = useState<Record<string, string>>({});

  const toggle = (q: AskQuestion, label: string) => {
    const current = picked[q.question] ?? [];
    const next = q.multiSelect
      ? current.includes(label)
        ? current.filter((l) => l !== label)
        : [...current, label]
      : [label];
    setPicked({ ...picked, [q.question]: next });
    if (!q.multiSelect) setCustom({ ...custom, [q.question]: '' });
  };

  const answerOf = (q: AskQuestion) => custom[q.question]?.trim() || (picked[q.question] ?? []).join(', ');
  const ready = questions.every((q) => answerOf(q));

  return (
    <div className="perm question">
      <div className="perm-head">
        <Icon name="claude" />
        <strong>{t('chat.perm.asks', { agent })}</strong>
        <TimeStamp ts={ts} />
      </div>
      {questions.map((q) => (
        <div
          key={q.question}
          className="q"
        >
          <div className="q-title">
            {q.header && <span className="chip tiny accent">{q.header}</span>} {q.question}
          </div>
          <div className="q-options">
            {q.options.map((o) => (
              <button
                key={o.label}
                className={`q-option${(picked[q.question] ?? []).includes(o.label) ? ' on' : ''}`}
                onClick={() => toggle(q, o.label)}
              >
                <strong>{o.label}</strong>
                {o.description && <span>{o.description}</span>}
              </button>
            ))}
          </div>
          <input
            className="q-custom"
            placeholder={t('chat.perm.customOption')}
            value={custom[q.question] ?? ''}
            onChange={(e) => setCustom({ ...custom, [q.question]: e.target.value })}
          />
        </div>
      ))}
      <div className="perm-actions">
        <button
          className="btn primary"
          disabled={!ready || busy}
          onClick={() =>
            void send({ behavior: 'allow', answers: Object.fromEntries(questions.map((q) => [q.question, answerOf(q)])) })
          }
        >
          {t('chat.perm.answer')}
        </button>
        <button
          className="btn ghost"
          disabled={busy}
          onClick={() =>
            void send({ behavior: 'deny', message: 'Пользователь не стал отвечать на вопрос.' }) // i18n-ok: model prompt
          }
        >
          {t('chat.perm.skip')}
        </button>
      </div>
    </div>
  );
}
