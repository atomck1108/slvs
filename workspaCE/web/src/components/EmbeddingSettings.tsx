import { useApi, errorText } from '../api.ts';
import { embedLastCall, embedLine, type EmbedStatus } from '../embedText.ts';

/**
 * «Настройки» → «Программы» → «Отбор по смыслу»: эмбеддинги через BotHub (`desk-server/src/embed.rs`).
 * С ключом BotHub агентам и куратору идут уроки, близкие к задаче, повторы уроков и фраз касаний не
 * копятся, мини-чат компаньона вспоминает старое по теме. Без ключа всё работает как раньше. Только
 * состояние: модель и размерность — `bothubUsage.embedModel` и `embedDimensions` в desk.config.json.
 */
export function EmbeddingSettings() {
  const { data, error } = useApi<EmbedStatus>('/api/embed');
  return (
    <section className="card">
      <div className="card-title">Отбор по смыслу</div>
      <p className="muted small">
        Эмбеддинги BotHub: агентам и куратору идут уроки проекта, близкие к задаче, а не весь список; почти одинаковые уроки и фразы касаний не
        копятся; мини-чат компаньона вспоминает старые сообщения по теме. Без ключа BotHub всё работает как раньше.
      </p>
      {!data ? (
        <p className="muted small">{error ? errorText(error) : 'Загрузка…'}</p>
      ) : (
        <>
          <p className="small">{embedLine(data)}</p>
          {embedLastCall(data.stats) && <p className="muted small">{embedLastCall(data.stats)}</p>}
          {data.stats.lastError && (
            <p className="error small">
              Последняя ошибка{data.stats.lastErrorAt ? ` (${new Date(data.stats.lastErrorAt).toLocaleString()})` : ''}: {data.stats.lastError}
            </p>
          )}
        </>
      )}
    </section>
  );
}
