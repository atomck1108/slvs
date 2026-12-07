import { useState } from 'react';
import { api, errorText } from '../api.ts';
import { useDesk } from '../desk.ts';
import { Icon } from './Icon.tsx';

/** «git fetch --prune» во всех репозиториях проекта — в шапке страницы репозиториев. */
export function GitFetchButton({ url, onDone }: { url: string; onDone?: () => void }) {
  const { notify } = useDesk();
  const [fetching, setFetching] = useState(false);
  const run = async () => {
    setFetching(true);
    try {
      const results = await api<{ repo: string; ok: boolean; error?: string }[]>(url, { json: {} });
      const failed = results.filter((r) => !r.ok);
      notify(
        failed.length
          ? `git fetch: ${results.length - failed.length} ок, ошибки — ${failed.map((f) => `${f.repo}: ${f.error}`).join('; ')}`
          : `git fetch: обновлено ${results.length} репозиториев`,
        failed.length ? 'error' : 'ok',
      );
      onDone?.();
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setFetching(false);
    }
  };
  return (
    <button
      className="btn ghost small"
      onClick={() => void run()}
      disabled={fetching}
      title="git fetch --prune во всех репозиториях"
    >
      {fetching ? <span className="spinner small" /> : <Icon name="download" />}
      git fetch
    </button>
  );
}
