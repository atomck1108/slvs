import { memo, useRef, useState, type ReactNode } from 'react';
import ReactMarkdown, { defaultUrlTransform } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import type { Attachment } from '../../../shared/types.ts';
import { useLinks } from '../desk.ts';
import { Icon } from './Icon.tsx';
import { outsideCode, taskLinks } from '../mdLinks.ts';
import { classifyHref, linkUsable, tauriInvoke } from '../links.ts';
import { taskLinkTarget } from '../taskChat.ts';
import { t, useLang } from '../i18n/index.ts';

// file:// — путь на ПК: в окне S.L.V.S. открывается в файловом менеджере, в браузере — текст (`links.ts`).
const EXTRA_PROTOCOLS = /^(obsidian|vscode|file):/i;

function urlTransform(url: string): string {
  return EXTRA_PROTOCOLS.test(url) ? url : defaultUrlTransform(url);
}

function wikilinks(md: string, vault: string, repos: Set<string>): string {
  return outsideCode(md, (text) =>
    text.replace(/\[\[([^\]|]+)(?:\|([^\]]+))?\]\]/g, (_m, target: string, alias?: string) => {
      const label = (alias ?? target).trim();
      const name = target.trim();
      const taskId = /^(\d{4,6})\b/.exec(name)?.[1];
      if (taskId) return `[${label}](#/tasks/${taskId})`;
      if (repos.has(name)) return `[${label}](#/projects/${encodeURIComponent(name)})`;
      return `[${label}](obsidian://open?vault=${encodeURIComponent(vault)}&file=${encodeURIComponent(name)})`;
    }),
  );
}

/** Textile-картинки Redmine «!file.png!» → картинка через прокси вложений. */
function redmineImages(md: string, attachments: Attachment[]): string {
  if (!attachments.length) return md;
  return outsideCode(md, (text) =>
    text.replace(/!([^!\s][^!\n]*?\.(?:png|jpe?g|gif|webp))!/gi, (match, file: string) => {
      let decoded = file;
      try {
        decoded = decodeURIComponent(file);
      } catch {
        // оставляем как есть
      }
      const attachment = attachments.find((a) => a.filename === decoded || a.filename === file);
      return attachment ? `![${attachment.filename}](/api/redmine/attachments/${attachment.id})` : match;
    }),
  );
}

interface Props {
  text: string;
  attachments?: Attachment[];
  className?: string;
}

/** «#12» в тексте — чат этой задачи в панели, а не доска с подсвеченной карточкой. */
function MdLink({ href, children }: { href?: string; children?: ReactNode }) {
  useLang();
  const { openTaskChat } = useLinks();
  // Ctrl/⌘/средняя кнопка оставляют обычное поведение (доска в новой вкладке).
  const task = openTaskChat ? taskLinkTarget(href) : null;
  if (task && openTaskChat) {
    return (
      <a
        href={href}
        title={t('chat.md.openTaskChat', { number: task.number })}
        onClick={(e) => {
          if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
          e.preventDefault();
          openTaskChat(task.project, task.number);
        }}
      >
        {children}
      </a>
    );
  }
  // Ссылка некуда (путь ПК на телефоне, относительный путь, `javascript:`) — просто текст.
  if (!linkUsable(href, tauriInvoke() !== null)) return <span title={href}>{children}</span>;
  // Щелчок разбирает `installLinkHandler`: в окне Tauri внешнее — в системный браузер.
  const kind = classifyHref(href).kind;
  const tab = kind === 'external' || kind === 'resource';
  return (
    <a
      href={href}
      target={tab ? '_blank' : undefined}
      rel={tab ? 'noopener noreferrer' : undefined}
      title={kind === 'local' ? t('chat.md.showInFiles', { href: href ?? '' }) : undefined}
    >
      {children}
    </a>
  );
}

function MdPre({ children }: { children?: ReactNode }) {
  return <CodeBlock>{children}</CodeBlock>;
}

function MdImg({ src, alt }: { src?: unknown; alt?: string }) {
  return (
    <a
      href={typeof src === 'string' ? src : undefined}
      target="_blank"
      rel="noreferrer"
    >
      <img
        src={typeof src === 'string' ? src : undefined}
        alt={alt ?? ''}
        loading="lazy"
      />
    </a>
  );
}

// Постоянные плагины и компоненты: при перерисовке (поток ответа) ссылки, блоки кода и картинки
// не пересоздаются заново — CodeBlock не теряет «скопировано», картинки не перезагружаются.
const REMARK_PLUGINS = [remarkGfm];
const COMPONENTS = { a: MdLink, pre: MdPre, img: MdImg };

export const Markdown = memo(function Markdown({ text, attachments, className }: Props) {
  const { vaultName, repoNames, boardProject } = useLinks();
  let source = taskLinks(wikilinks(text, vaultName, repoNames), boardProject);
  if (attachments) source = redmineImages(source, attachments);
  return (
    <div className={className ? `md ${className}` : 'md'}>
      <ReactMarkdown remarkPlugins={REMARK_PLUGINS} urlTransform={urlTransform} components={COMPONENTS}>
        {source}
      </ReactMarkdown>
    </div>
  );
});

/** Копирует текст; без HTTPS (дома по Wi-Fi) clipboard API нет — запасной путь через execCommand. */
async function writeClipboard(text: string): Promise<boolean> {
  try {
    if (window.isSecureContext && navigator.clipboard) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // ниже запасной путь
  }
  const area = document.createElement('textarea');
  area.value = text;
  area.setAttribute('readonly', '');
  area.style.position = 'fixed';
  area.style.opacity = '0';
  document.body.appendChild(area);
  area.select();
  let ok = false;
  try {
    ok = document.execCommand('copy');
  } catch {
    ok = false;
  }
  area.remove();
  return ok;
}

/** Блок кода из markdown с кнопкой «Копировать». */
function CodeBlock({ children }: { children: ReactNode }) {
  useLang();
  const ref = useRef<HTMLPreElement>(null);
  const [state, setState] = useState<'idle' | 'ok' | 'fail'>('idle');
  const copy = async () => {
    const text = (ref.current?.innerText ?? '').replace(/\n$/, '');
    const ok = await writeClipboard(text);
    setState(ok ? 'ok' : 'fail');
    setTimeout(() => setState('idle'), 1500);
  };
  return (
    <div className="code-block">
      <pre ref={ref}>{children}</pre>
      <button
        type="button"
        className={`code-copy ${state}`}
        onClick={() => void copy()}
        title={t('common.copy')}
        aria-label={t('chat.md.copyCode')}
      >
        <Icon name={state === 'ok' ? 'check' : 'copy'} />
        <span>{state === 'ok' ? t('common.copied') : state === 'fail' ? t('chat.md.copyFail') : t('common.copy')}</span>
      </button>
    </div>
  );
}
