// Хвост сохранённого разговора куратора, пока живой ленты нет (`curatorTail`): после перезапуска панели
// чат куратора с первого кадра показывает прошлый разговор, а не пустой новый чат.
import type { ChatItem } from '../../../../shared/types.ts';
import { useApi } from '../../api.ts';
import { t, useLang } from '../../i18n/index.ts';
import { ChatLog } from './ChatLog.tsx';

/** Сколько последних элементов разговора показать (столько же отдаёт снимок живой сессии). */
const TAIL = 200;
const noAnswer = async () => {};
const noQueue = () => {};
const noOlder = async () => false;
const NO_SPEND = new Map();

export function CuratorTail({ sdk, waking, verboseTools }: { sdk: string; waking: boolean; verboseTools: boolean }) {
  useLang();
  // Транскрипт читается с диска (повторно — из кэша сервера): миллисекунды, а не секунды подъёма.
  const page = useApi<{ items: ChatItem[]; older: number }>(`/api/claude/sessions/stored/${encodeURIComponent(sdk)}/items?limit=${TAIL}`);
  return (
    <>
      <ChatLog
        key={`tail:${sdk}`}
        items={page.data?.items ?? []}
        older={0}
        loadOlder={noOlder}
        answer={noAnswer}
        spend={NO_SPEND}
        running={false}
        queueAction={noQueue}
        ended
        verboseTools={verboseTools}
      />
      <div
        className="stall-bar silent link-bar"
        role="status"
      >
        {waking ? t('chat.tail.waking') : t('chat.tail.idle')}
      </div>
    </>
  );
}
