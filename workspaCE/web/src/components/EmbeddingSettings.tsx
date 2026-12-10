import { useApi, errorText } from '../api.ts';
import { dateFormat, t } from '../i18n/index.ts';
import { embedLastCall, embedLine, type EmbedStatus } from '../embedText.ts';

/**
 * «Настройки» → «Программы» → «Отбор по смыслу»: эмбеддинги через BotHub (`desk-server/src/embed.rs`).
 * С ключом BotHub агентам и куратору идут уроки, близкие к задаче, повторы уроков и фраз не копятся,
 * старое вспоминается по теме. Без ключа всё работает как раньше. Только
 * состояние: модель и размерность — `bothubUsage.embedModel` и `embedDimensions` в desk.config.json.
 */
export function EmbeddingSettings() {
  const { data, error } = useApi<EmbedStatus>('/api/embed');
  return (
    <section className="card">
      <div className="card-title">{t('settings.embed.title')}</div>
      <p className="muted small">
        {t('settings.embed.hint')}
      </p>
      {!data ? (
        <p className="muted small">{error ? errorText(error) : t('common.loading')}</p>
      ) : (
        <>
          <p className="small">{embedLine(data)}</p>
          {embedLastCall(data.stats) && <p className="muted small">{embedLastCall(data.stats)}</p>}
          {data.stats.lastError && (
            <p className="error small">
              {t('settings.embed.lastError')}{data.stats.lastErrorAt ? ` (${dateFormat({ dateStyle: 'short', timeStyle: 'medium' }).format(new Date(data.stats.lastErrorAt))})` : ''}: {data.stats.lastError}
            </p>
          )}
        </>
      )}
    </section>
  );
}
