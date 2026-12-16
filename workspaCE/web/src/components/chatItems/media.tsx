import { useCallback, useEffect, useRef, useState } from 'react';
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
      <ZoomStage src={download ?? src} alt={caption ?? name} onClose={onClose} />
    </div>,
    document.body,
  );
}

type View = { s: number; x: number; y: number };
const MAX_SCALE = 6;
const TAP_SLOP = 10;
const DOUBLE_TAP_MS = 300;

/**
 * Свой зум картинки вместо масштаба страницы: щипок двумя пальцами или колесо мыши увеличивают,
 * увеличенную картинку двигают одним пальцем или мышью, двойное касание увеличивает или сбрасывает.
 * Одиночное касание без увеличения закрывает просмотр.
 */
function ZoomStage({ src, alt, onClose }: { src: string; alt: string; onClose: () => void }) {
  const stageRef = useRef<HTMLDivElement>(null);
  const imgRef = useRef<HTMLImageElement>(null);
  const view = useRef<View>({ s: 1, x: 0, y: 0 });
  const [zoomed, setZoomed] = useState(false);

  const apply = useCallback((next: View) => {
    const stage = stageRef.current;
    const img = imgRef.current;
    if (!stage || !img) return;
    const s = Math.min(MAX_SCALE, Math.max(1, next.s));
    const maxX = Math.max(0, (img.offsetWidth * s - stage.clientWidth) / 2);
    const maxY = Math.max(0, (img.offsetHeight * s - stage.clientHeight) / 2);
    const v = { s, x: Math.min(maxX, Math.max(-maxX, next.x)), y: Math.min(maxY, Math.max(-maxY, next.y)) };
    view.current = v;
    img.style.transform = `translate(${v.x}px, ${v.y}px) scale(${v.s})`;
    setZoomed(v.s > 1.01);
  }, []);

  /** Точка экрана в координатах от центра сцены. */
  const local = useCallback((cx: number, cy: number) => {
    const r = stageRef.current!.getBoundingClientRect();
    return { x: cx - r.left - r.width / 2, y: cy - r.top - r.height / 2 };
  }, []);

  /** Масштаб в s раз так, чтобы точка p осталась под пальцем или курсором. */
  const zoomAt = useCallback(
    (p: { x: number; y: number }, s: number) => {
      const v = view.current;
      const k = Math.min(MAX_SCALE, Math.max(1, s)) / v.s;
      apply({ s: v.s * k, x: p.x - k * (p.x - v.x), y: p.y - k * (p.y - v.y) });
    },
    [apply],
  );

  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      zoomAt(local(e.clientX, e.clientY), view.current.s * Math.exp(-e.deltaY * 0.002));
    };
    stage.addEventListener('wheel', onWheel, { passive: false });
    return () => stage.removeEventListener('wheel', onWheel);
  }, [zoomAt, local]);

  const pointers = useRef(new Map<number, { x: number; y: number }>());
  const gesture = useRef({ moved: false, multi: false, sx: 0, sy: 0 });
  const lastTap = useRef<{ t: number; x: number; y: number } | null>(null);
  const closeTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(closeTimer.current), []);

  const onPointerDown = (e: React.PointerEvent) => {
    if (e.pointerType === 'mouse' && e.button !== 0) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    pointers.current.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (pointers.current.size === 1) gesture.current = { moved: false, multi: false, sx: e.clientX, sy: e.clientY };
    else gesture.current.multi = true;
  };

  const onPointerMove = (e: React.PointerEvent) => {
    const map = pointers.current;
    const prev = map.get(e.pointerId);
    if (!prev) return;
    const g = gesture.current;
    if (Math.hypot(e.clientX - g.sx, e.clientY - g.sy) > TAP_SLOP) g.moved = true;
    if (map.size >= 2) {
      const [a, b] = [...map.entries()].slice(0, 2);
      const other = a[0] === e.pointerId ? b[1] : a[1];
      const before = Math.hypot(prev.x - other.x, prev.y - other.y);
      const after = Math.hypot(e.clientX - other.x, e.clientY - other.y);
      const midBefore = local((prev.x + other.x) / 2, (prev.y + other.y) / 2);
      const midAfter = local((e.clientX + other.x) / 2, (e.clientY + other.y) / 2);
      if (before > 0) zoomAt(midBefore, (view.current.s * after) / before);
      const v = view.current;
      apply({ ...v, x: v.x + midAfter.x - midBefore.x, y: v.y + midAfter.y - midBefore.y });
    } else if (view.current.s > 1) {
      const v = view.current;
      apply({ ...v, x: v.x + e.clientX - prev.x, y: v.y + e.clientY - prev.y });
    }
    map.set(e.pointerId, { x: e.clientX, y: e.clientY });
  };

  const onPointerUp = (e: React.PointerEvent) => {
    const map = pointers.current;
    if (!map.delete(e.pointerId) || map.size > 0) return;
    const g = gesture.current;
    if (e.type === 'pointercancel' || g.moved || g.multi) {
      lastTap.current = null;
      return;
    }
    const now = Date.now();
    const prev = lastTap.current;
    if (prev && now - prev.t < DOUBLE_TAP_MS && Math.hypot(e.clientX - prev.x, e.clientY - prev.y) < 30) {
      window.clearTimeout(closeTimer.current);
      lastTap.current = null;
      if (view.current.s > 1.01) apply({ s: 1, x: 0, y: 0 });
      else zoomAt(local(e.clientX, e.clientY), 2.5);
      return;
    }
    lastTap.current = { t: now, x: e.clientX, y: e.clientY };
    if (view.current.s <= 1.01) closeTimer.current = window.setTimeout(onClose, DOUBLE_TAP_MS);
  };

  return (
    <div
      ref={stageRef}
      className={zoomed ? 'image-viewer-stage zoomed' : 'image-viewer-stage'}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
    >
      <img ref={imgRef} src={src} alt={alt} draggable={false} />
    </div>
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
