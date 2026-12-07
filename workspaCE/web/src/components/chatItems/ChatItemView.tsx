import { memo, useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { ChatItem } from '../../../../shared/types.ts';
import { noticeText, useAgentName } from '../../agent.ts';
import { StripCuesContext } from '../../companion/CompanionDock.tsx';
import { sayLines, stripCues } from '../../companion/tags.ts';
import { formatCost, formatDuration } from '../../format.ts';
import { readImagePath, sharedMedia } from '../../sharedMedia.ts';
import { spendText, spendTitle, type TurnSpend } from '../../turnSpend.ts';
import { typingNow } from '../../typing.ts';
import { Icon } from '../Icon.tsx';
import { Markdown } from '../Markdown.tsx';
import { PermissionItem } from './Permission.tsx';
import { type Answer, TypingDots, TimeStamp } from './basics.tsx';
import { Thumb, SharedMediaView, ReadThumbs } from './media.tsx';
import { ToolItem } from './tools.tsx';

/** Пока ответ печатается, markdown разбирается заново не чаще раза в STREAM_RENDER_MS (весь текст каждый раз). */
const STREAM_RENDER_MS = 100;
const STREAM_TYPING_RENDER_MS = 1000;

function StreamingMarkdown({ text, streaming }: { text: string; streaming: boolean }) {
  const [shown, setShown] = useState(text);
  const last = useRef(0);
  useEffect(() => {
    if (!streaming) {
      setShown(text);
      return;
    }
    // Пока печатают в поле ввода — реже: каждый разбор и кадр отнимают время у нажатий.
    const wait = last.current + (typingNow() ? STREAM_TYPING_RENDER_MS : STREAM_RENDER_MS) - Date.now();
    if (wait <= 0) {
      last.current = Date.now();
      setShown(text);
      return;
    }
    const t = setTimeout(() => {
      last.current = Date.now();
      setShown(text);
    }, wait);
    return () => clearTimeout(t);
  }, [text, streaming]);
  return <Markdown text={streaming ? shown : text} />;
}

/** Текст ответа; в чате куратора теги компаньона (`[happy]`, `[motion:wave]`) вырезаны. */
function AssistantText({ text, streaming }: { text: string; streaming: boolean }) {
  const strip = useContext(StripCuesContext);
  const shown = useMemo(() => (strip ? stripCues(text, streaming) : text), [strip, text, streaming]);
  // Ответ только из реплик аватара: в ленте — пометка, а не пустой ход.
  const said = useMemo(() => (strip && !streaming && !shown.trim() ? sayLines(text) : []), [strip, streaming, shown, text]);
  if (said.length)
    return (
      <div
        className="msg-avatar-only"
        title={said.join('\n')}
      >
        💬 реплика аватара
      </div>
    );
  return (
    <StreamingMarkdown
      text={shown}
      streaming={streaming}
    />
  );
}

/** Элемент ленты; перерисовывается, только когда сменился сам элемент (стрим меняет один, последний). */
/** Действие с сообщением в очереди панели. */
export type QueueAction = (id: string, action: 'remove' | 'send') => void;

function NoticeView({ level, text, ts }: { level: string; text: string; ts: string }) {
  const agent = useAgentName();
  return (
    <div className={`notice ${level}`}>
      <TimeStamp ts={ts} /> {noticeText(text, agent)}
    </div>
  );
}

export const ChatItemView = memo(function ChatItemView({
  item,
  answer,
  spend,
  queueAction,
  ended,
}: {
  item: ChatItem;
  answer: Answer;
  spend?: TurnSpend;
  queueAction?: QueueAction;
  /** Сессия закрыта или упала: очередь уже не уйдёт. */
  ended?: boolean;
}) {
  switch (item.kind) {
    case 'user':
      return (
        <div className={`msg-user${item.queued ? ' queued' : ''}`}>
          {item.withContext && <span className="ctx-tag">+ контекст задачи</span>}
          {item.attachments?.length ? (
            <div className="msg-attachments">
              {item.attachments.map((a) =>
                a.image ? (
                  <Thumb
                    key={a.url}
                    src={a.url}
                    full={a.url}
                    name={a.name}
                    className="msg-attach-img"
                  />
                ) : (
                  <a
                    key={a.url}
                    href={a.url}
                    download={a.name}
                    className="msg-attach-file"
                  >
                    <Icon name="clip" /> {a.name}
                  </a>
                ),
              )}
            </div>
          ) : null}
          {item.attachments?.some((a) => a.note) && (
            <div className="msg-attach-notes">
              {item.attachments
                .filter((a) => a.note)
                .map((a) => (
                  <div key={a.url}>
                    {a.name}: {a.note}
                  </div>
                ))}
            </div>
          )}
          {item.text && <div className="bubble">{item.text}</div>}
          {!item.queued && <TimeStamp ts={item.ts} />}
          {item.queued && (
            <div className="queued-tag">
              <TimeStamp ts={item.ts} />
              {ended ? (
                <span title="Сессия завершилась раньше, чем сообщение ушло модели">не доставлено</span>
              ) : (
                <>
                  <span title="Модель ещё отвечает на прошлое сообщение: это уйдёт, когда она закончит">
                    <Icon name="history" /> в очереди
                  </span>
                  {queueAction && (
                    <>
                      <button
                        className="link-btn"
                        onClick={() => queueAction(item.id, 'send')}
                        title="Отправить сейчас: Claude Code вставит его посреди хода"
                      >
                        отправить сейчас
                      </button>
                      <button
                        className="link-btn"
                        onClick={() => queueAction(item.id, 'remove')}
                        title="Убрать из очереди: модель его не получит"
                      >
                        убрать
                      </button>
                    </>
                  )}
                </>
              )}
            </div>
          )}
        </div>
      );
    case 'assistant':
      return (
        <div className={`msg-assistant${item.streaming ? ' streaming' : ''}`}>
          {item.text ? (
            <AssistantText
              text={item.text}
              streaming={item.streaming}
            />
          ) : (
            <TypingDots />
          )}
          <TimeStamp ts={item.ts} />
        </div>
      );
    case 'thinking':
      return (
        <details className="thinking">
          <summary>Размышления</summary>
          <div className="small">{item.text}</div>
        </details>
      );
    case 'tool': {
      const media = sharedMedia(item);
      if (media)
        return (
          <SharedMediaView
            media={media}
            ts={item.ts}
          />
        );
      const read = readImagePath(item);
      return (
        <>
          <ToolItem item={item} />
          {read && <ReadThumbs tools={[item]} />}
        </>
      );
    }
    case 'permission':
      return (
        <PermissionItem
          item={item}
          answer={answer}
        />
      );
    case 'result':
      return (
        <div className={`turn-end${item.isError ? ' error' : ''}`}>
          <span>
            {item.isError ? `Ошибка: ${item.text ?? ''}` : 'Готово'} · {formatDuration(item.durationMs)} ·{' '}
            {spend ? (
              <span
                className="turn-spend"
                title={spendTitle(spend)}
              >
                {spendText(spend)}
              </span>
            ) : (
              formatCost(item.costUsd)
            )}
          </span>
          <TimeStamp ts={item.ts} />
        </div>
      );
    case 'notice':
      return (
        <NoticeView
          level={item.level}
          text={item.text}
          ts={item.ts}
        />
      );
    default:
      return null;
  }
});
