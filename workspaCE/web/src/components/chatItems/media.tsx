import { useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import type { ChatItem } from '../../../../shared/types.ts';
import { formatSize } from '../../attach.ts';
import { localImageUrl, readImagePath, type SharedMedia } from '../../sharedMedia.ts';
import { t } from '../../i18n/index.ts';
import { Icon } from '../Icon.tsx';
import { TimeStamp } from './basics.tsx';

/** Картинка во весь экран (ПК и телефон): нажатие на фон, «×» или Esc закрывают только просмотр. */
export function ImageViewer({ src, name, caption, download, onClose }: { src: string; name: string; caption?: string | null; download?: string; onClose: () => void }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.stopPropagation();
      onClose();
    };
    document.addEventListener('keydown', onKey, true);
    return () => document.removeEventListener('keydown', onKey, true);
  }, [onClose]);
  return createPortal(
    <div
      className="image-viewer"
      role="dialog"
      aria-modal="true"
      aria-label={caption ?? name}
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="image-viewer-bar">
        <span className="ellipsis">{caption ?? name}</span>
        <a
          className="btn small"
          href={download ?? src}
          download={name}
        >
          <Icon name="download" /> {t('chat.media.download')}
        </a>
        <a
          className="btn small ghost"
          href={download ?? src}
          target="_blank"
          rel="noreferrer"
        >
          <Icon name="external" /> {t('chat.media.original')}
        </a>
        <button
          className="icon-btn"
          onClick={onClose}
          aria-label={t('chat.media.closeViewer')}
          title={t('chat.media.closeEsc')}
        >
          <Icon name="x" />
        </button>
      </div>
      <img
        src={download ?? src}
        alt={caption ?? name}
        onClick={onClose}
      />
    </div>,
    document.body,
  );
}

/** Картинка в ленте: превью, по нажатию — во весь экран. */
export function Thumb({ src, full, name, caption, className }: { src: string; full: string; name: string; caption?: string | null; className: string }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        type="button"
        className={className}
        title={caption ? `${caption} — ${name}` : name}
        onClick={() => setOpen(true)}
      >
        <img
          src={src}
          alt={caption ?? name}
          loading="lazy"
        />
      </button>
      {open && (
        <ImageViewer
          src={src}
          download={full}
          name={name}
          caption={caption}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}

/** Что модель показала владельцу (`show_image` / `share_file`): картинка или файл с подписью. */
export function SharedMediaView({ media, ts }: { media: SharedMedia; ts: string }) {
  return (
    <div className={`msg-shared ${media.shown}`}>
      {media.shown === 'image' ? (
        <Thumb
          src={media.preview ?? media.url}
          full={media.url}
          name={media.name}
          caption={media.caption}
          className="msg-shared-img"
        />
      ) : (
        <a
          href={media.url}
          download={media.name}
          className="msg-attach-file"
          title={t('chat.media.download')}
        >
          <Icon name="download" /> {media.name}
          {media.size !== null && <span className="muted small"> · {formatSize(media.size)}</span>}
        </a>
      )}
      {media.caption && <div className="msg-shared-caption">{media.caption}</div>}
      {media.note && <div className="msg-attach-notes">{media.note}</div>}
      <TimeStamp ts={ts} />
    </div>
  );
}

/** Миниатюры картинок, которые модель прочитала (`Read`): без лишних токенов, файл читает панель. */
export function ReadThumbs({ tools }: { tools: Extract<ChatItem, { kind: 'tool' }>[] }) {
  const paths = [...new Set(tools.map(readImagePath).filter((p): p is string => p !== null))].slice(0, 6);
  if (!paths.length) return null;
  return (
    <div className="read-thumbs">
      {paths.map((p) => (
        <Thumb
          key={p}
          src={localImageUrl(p)}
          full={localImageUrl(p)}
          name={p.slice(p.lastIndexOf('/') + 1)}
          caption={p}
          className="read-thumb"
        />
      ))}
    </div>
  );
}
