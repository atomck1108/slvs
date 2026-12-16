import { memo, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import type { ChatItem } from '../../../../shared/types.ts';
import { noticeText, useAgentName } from '../../agent.ts';
import { formatCost, formatDuration } from '../../format.ts';
import { readImagePath, sharedMedia } from '../../sharedMedia.ts';
import { spendText, spendTitle, type TurnSpend } from '../../turnSpend.ts';
import { typingNow } from '../../typing.ts';
import { t, useLang } from '../../i18n/index.ts';
import { Icon } from '../Icon.tsx';
import { Markdown } from '../Markdown.tsx';
import { PermissionItem } from './Permission.tsx';
import { ReplyTextContext } from './replyText.ts';
import { type Answer, TypingDots, TimeStamp } from './basics.tsx';
import { Thumb, SharedMediaView, ReadThumbs } from './media.tsx';
import { OpenDetails, useOpen } from './openState.tsx';
import { ToolItem } from './tools.tsx';
import { serviceMessage, type ServiceMessage } from '../../chatService.ts';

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

/** Текст ответа; разметку сборки убирает фильтр ленты (`ReplyTextContext`). */
function AssistantText({ text, streaming }: { text: string; streaming: boolean }) {
  const filter = useContext(ReplyTextContext);
  const reply = useMemo(() => (filter ? filter(text, streaming) : { shown: text }), [filter, text, streaming]);
  // Для ленты в ответе ничего: пометка, а не пустой ход.
  if (reply.note)
    return (
      <div
        className="msg-note-only"
        title={reply.note.title}
      >
        {reply.note.label}
      </div>
    );
  return (
    <StreamingMarkdown
      text={reply.shown}
      streaming={streaming}
    />
  );
}

/** Элемент ленты; перерисовывается, только когда сменился сам элемент (стрим меняет один, последний). */
/** Действие с сообщением в очереди панели. */
export type QueueAction = (id: string, action: 'remove' | 'send') => void;
/** «Изменить» / «Удалить» у последнего сообщения владельца (решает панель: можно ли сейчас). */
export type UserAction = (action: 'edit' | 'remove') => void;

/** Кнопки «Изменить» и «Удалить» под последним сообщением владельца; `block` — почему сейчас нельзя. */
function UserActions({ act, block }: { act: (a: 'edit' | 'remove') => void; block: string | null }) {
  useLang();
  return (
    <span className={`msg-actions${block ? ' blocked' : ''}`}>
      <button
        className="msg-action"
        aria-disabled={Boolean(block)}
        onClick={() => act('edit')}
        title={block ?? t('chat.item.editTitle')}
        aria-label={t('chat.item.editLabel')}
      >
        <Icon name="edit" />
      </button>
      <button
        className="msg-action"
        aria-disabled={Boolean(block)}
        onClick={() => act('remove')}
        title={block ?? t('chat.item.deleteTitle')}
        aria-label={t('chat.item.deleteLabel')}
      >
        <Icon name="trash" />
      </button>
    </span>
  );
}

/** Контекстное меню последнего сообщения владельца (правая кнопка, долгое нажатие на телефоне). */
function UserMenu({ at, text, block, act, close }: { at: { x: number; y: number }; text: string; block: string | null; act: (a: 'edit' | 'remove') => void; close: () => void }) {
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape') close();
    };
    window.addEventListener('pointerdown', close);
    window.addEventListener('keydown', key);
    window.addEventListener('scroll', close, true);
    window.addEventListener('blur', close);
    return () => {
      window.removeEventListener('pointerdown', close);
      window.removeEventListener('keydown', key);
      window.removeEventListener('scroll', close, true);
      window.removeEventListener('blur', close);
    };
  }, [close]);
  const x = Math.max(4, Math.min(at.x, window.innerWidth - 200));
  const y = Math.max(4, Math.min(at.y, window.innerHeight - 140));
  const item = (label: string, icon: 'edit' | 'trash' | 'copy', run: () => void, off = false) => (
    <button
      role="menuitem"
      className="msg-menu-item"
      aria-disabled={off}
      onClick={() => {
        close();
        run();
      }}
    >
      <Icon name={icon} /> {label}
    </button>
  );
  return createPortal(
    <div
      className="msg-menu"
      role="menu"
      style={{ left: x, top: y }}
      onPointerDown={(e) => e.stopPropagation()}
    >
      {item(t('common.edit'), 'edit', () => act('edit'), Boolean(block))}
      {item(t('common.delete'), 'trash', () => act('remove'), Boolean(block))}
      {text && item(t('chat.item.copyText'), 'copy', () => void navigator.clipboard?.writeText(text).catch(() => undefined))}
      {block && <div className="msg-menu-hint">{block}</div>}
    </div>,
    document.body,
  );
}

function NoticeView({ level, text, ts }: { level: string; text: string; ts: string }) {
  const agent = useAgentName();
  return (
    <div className={`notice ${level}`}>
      <TimeStamp ts={ts} /> {noticeText(text, agent)}
    </div>
  );
}

/** Сообщение доски, панели, куратора или MCP: одной свёрнутой строкой (источник — значком и в подсказке), по клику — целиком. */
function ServiceMessageView({ item, service }: { item: Extract<ChatItem, { kind: 'user' }>; service: ServiceMessage }) {
  useLang();
  const [open, toggle] = useOpen(`${item.id}:service`);
  return (
    <div className={`msg-service from-${service.from}${item.queued ? ' queued' : ''}`}>
      <button
        className="msg-service-head"
        onClick={toggle}
        aria-expanded={open}
        title={`${t(`chat.service.${service.from}`)} · ${t(open ? 'chat.service.collapse' : 'chat.service.expand')}`}
      >
        <Icon
          name={SERVICE_ICON[service.from]}
          size={13}
        />
        <span className="msg-service-gist">{service.gist}</span>
        <TimeStamp ts={item.ts} />
        <Icon
          name={open ? 'chevronDown' : 'chevronRight'}
          size={13}
        />
      </button>
      {open && (
        <div className="msg-service-body">
          <Markdown text={service.body} />
          <Attachments item={item} />
        </div>
      )}
    </div>
  );
}

/** Вложения сообщения: картинки миниатюрами, файлы ссылками, заметки к ним. */
function Attachments({ item }: { item: Extract<ChatItem, { kind: 'user' }> }) {
  return (
    <>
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
    </>
  );
}

const SERVICE_ICON = { panel: 'panel', curator: 'claude', mcp: 'terminal' } as const;

function UserMessage({
  item,
  queueAction,
  ended,
  userAction,
  userBlock = null,
}: {
  item: Extract<ChatItem, { kind: 'user' }>;
  queueAction?: QueueAction;
  ended?: boolean;
  userAction?: UserAction;
  userBlock?: string | null;
}) {
  useLang();
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const closeMenu = useMemo(() => () => setMenu(null), []);
  return (
        <div
          className={`msg-user${item.queued ? ' queued' : ''}${userAction ? ' last-own' : ''}`}
          onContextMenu={
            userAction
              ? (e) => {
                  // Выделенный текст — родное меню (копировать); иначе — действия с сообщением.
                  if (window.getSelection()?.toString()) return;
                  e.preventDefault();
                  setMenu({ x: e.clientX, y: e.clientY });
                }
              : undefined
          }
        >
          {menu && userAction && (
            <UserMenu
              at={menu}
              text={item.text}
              block={userBlock}
              act={userAction}
              close={closeMenu}
            />
          )}
          {item.withContext && <span className="ctx-tag">{t('chat.item.taskContext')}</span>}
          <Attachments item={item} />
          {item.text && <div className="bubble">{item.text}</div>}
          {!item.queued &&
            (userAction ? (
              <div className="msg-user-foot">
                <UserActions
                  act={userAction}
                  block={userBlock}
                />
                <TimeStamp ts={item.ts} />
              </div>
            ) : (
              <TimeStamp ts={item.ts} />
            ))}
          {item.queued && (
            <div className="queued-tag">
              <TimeStamp ts={item.ts} />
              {ended ? (
                <span title={t('chat.item.notDeliveredTitle')}>{t('chat.item.notDelivered')}</span>
              ) : (
                <>
                  <span title={t('chat.item.queuedTitle')}>
                    <Icon name="history" /> {t('chat.item.queued')}
                  </span>
                  {queueAction && (
                    <>
                      <button
                        className="link-btn"
                        onClick={() => queueAction(item.id, 'send')}
                        title={t('chat.item.sendNowTitle')}
                      >
                        {t('chat.item.sendNow')}
                      </button>
                      <button
                        className="link-btn"
                        onClick={() => queueAction(item.id, 'remove')}
                        title={t('chat.item.unqueueTitle')}
                      >
                        {t('chat.item.unqueue')}
                      </button>
                    </>
                  )}
                </>
              )}
            </div>
          )}
        </div>
  );
}

export const ChatItemView = memo(function ChatItemView({
  item,
  answer,
  spend,
  queueAction,
  ended,
  userAction,
  userBlock,
}: {
  item: ChatItem;
  answer: Answer;
  spend?: TurnSpend;
  queueAction?: QueueAction;
  /** Сессия закрыта или упала: очередь уже не уйдёт. */
  ended?: boolean;
  /** Только у последнего сообщения владельца: «Изменить» и «Удалить». */
  userAction?: UserAction;
  /** Почему сейчас нельзя (идёт ход, чат закрыт); null — можно. */
  userBlock?: string | null;
}) {
  useLang();
  switch (item.kind) {
    case 'user': {
      const service = serviceMessage(item.text);
      if (service) return <ServiceMessageView item={item} service={service} />;
      return (
        <UserMessage
          item={item}
          queueAction={queueAction}
          ended={ended}
          userAction={userAction}
          userBlock={userBlock}
        />
      );
    }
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
        <OpenDetails
          id={item.id}
          className="thinking"
          summary={t('chat.item.thinking')}
        >
          <div className="small">{item.text}</div>
        </OpenDetails>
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
            {item.isError ? t('common.errorWith', { error: item.text ?? '' }) : t('common.done')} · {formatDuration(item.durationMs)} ·{' '}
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
