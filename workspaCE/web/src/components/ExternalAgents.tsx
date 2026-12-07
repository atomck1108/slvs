import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../api.ts';
import { SCOPE_LABEL, mcpAddCommand, projectsLabel, type ExternalScope, type ExternalStatus } from '../externalAgents.ts';
import { relativeTime } from '../format.ts';
import './ExternalAgents.css';

/**
 * «Настройки» → «Внешние агенты»: токены MCP доски для Claude Code или Codex из терминала
 * (`desk-server/src/board/external.rs`). Токен показывается один раз, в панели хранится хэш.
 * На ПК и с привязанного телефона.
 */
export function ExternalAgentsCard() {
  const [tick, setTick] = useState(0);
  const { data, error } = useApi<ExternalStatus>('/api/external-agents', tick);
  const [status, setStatus] = useState<ExternalStatus | null>(null);
  const [name, setName] = useState('');
  const [scope, setScope] = useState<ExternalScope>('read');
  const [projects, setProjects] = useState<string[]>([]);
  const [created, setCreated] = useState<ExternalStatus['created'] | null>(null);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const s = status ?? data;

  useEffect(() => {
    if (data) setStatus(data);
  }, [data]);

  if (!s) {
    return (
      <section className="card">
        <div className="card-title">Внешние агенты</div>
        <p className="muted small">{error ? `Недоступно: ${error} (нужен Rust-сервер S.L.V.S.)` : 'Загрузка…'}</p>
      </section>
    );
  }

  const run = async (url: string, method: string, json?: unknown) => {
    setBusy(true);
    setNote(null);
    try {
      const next = await api<ExternalStatus>(url, { method, json });
      setStatus(next);
      return next;
    } catch (e) {
      setNote(errorText(e));
      return null;
    } finally {
      setBusy(false);
    }
  };

  const create = async () => {
    const next = await run('/api/external-agents/tokens', 'POST', { name: name.trim(), scope, projects });
    if (next?.created) {
      setCreated(next.created);
      setCopied(false);
      setName('');
      setProjects([]);
    }
  };
  const revoke = async (id: string, tokenName: string) => {
    if (!confirm(`Отозвать токен «${tokenName}»? Агент с ним сразу потеряет доступ.`)) return;
    await run(`/api/external-agents/tokens/${encodeURIComponent(id)}`, 'DELETE');
    if (created?.item.id === id) setCreated(null);
    setTick((x) => x + 1);
  };
  const command = created ? mcpAddCommand(s.url, created.token) : mcpAddCommand(s.url, '<токен>');
  const copy = () => {
    void navigator.clipboard?.writeText(command).then(() => setCopied(true));
  };
  const toggleProject = (id: string, on: boolean) => setProjects((list) => (on ? [...list, id] : list.filter((p) => p !== id)));

  return (
    <section className="card ext-agents-card">
      <div className="card-title">
        Внешние агенты
        <span className={`chip tiny ${s.tokens.length ? 'ok' : 'muted'}`}>{s.tokens.length ? `токенов: ${s.tokens.length}` : 'нет токенов'}</span>
      </div>
      <p className="muted small">
        Claude Code или Codex из обычного терминала подключаются к доске по MCP: смотрят проекты и задачи, ждут смены фазы, читают итог. С правами
        «управление» они ещё заводят и запускают задачи, пишут агенту и останавливают его. Задачи от внешнего агента помечены на доске его именем, куратор
        получает о них заметку. Разрешения агентов внешний клиент не одобряет.
      </p>

      <h3 className="small">Новый токен</h3>
      <div className="ext-agents-form">
        <label className="field">
          <span>Имя</span>
          <input
            value={name}
            maxLength={60}
            placeholder="claude-terminal"
            onChange={(e) => setName(e.target.value)}
          />
        </label>
        <label className="field">
          <span>Права</span>
          <select
            value={scope}
            onChange={(e) => setScope(e.target.value as ExternalScope)}
          >
            <option value="read">Только чтение: проекты, задачи, вывод</option>
            <option value="manage">Управление: ещё создать, запустить, написать, остановить</option>
          </select>
        </label>
      </div>
      {s.projects.length > 1 && (
        <div className="settings-inline small ext-agents-projects">
          <span className="muted">Проекты (ничего не отмечено — все):</span>
          {s.projects.map((p) => (
            <label
              key={p.id}
              className="settings-toggle small"
            >
              <input
                type="checkbox"
                checked={projects.includes(p.id)}
                onChange={(e) => toggleProject(p.id, e.target.checked)}
              />
              {p.name}
            </label>
          ))}
        </div>
      )}
      <div className="settings-inline">
        <button
          type="button"
          className="btn small primary"
          disabled={busy || !name.trim()}
          onClick={() => void create()}
        >
          Создать токен
        </button>
        {note && <span className="small warn-text">{note}</span>}
      </div>

      {created && (
        <div className="banner ext-agents-created">
          <p className="small">
            Токен «{created.item.name}» ({SCOPE_LABEL[created.item.scope]}) создан. <b>Он показан один раз</b>: в панели хранится только хэш. Скопируйте
            команду и выполните её в терминале:
          </p>
          <code className="ext-agents-cmd">{command}</code>
          <div className="settings-inline">
            <button
              type="button"
              className="btn small"
              onClick={copy}
            >
              {copied ? 'Скопировано' : 'Копировать команду'}
            </button>
            <button
              type="button"
              className="btn small ghost"
              onClick={() => setCreated(null)}
            >
              Скрыть
            </button>
          </div>
        </div>
      )}

      <h3 className="small">Токены</h3>
      {s.tokens.length === 0 ? (
        <p className="muted small">Пока нет. Команда подключения (токен подставится после создания):</p>
      ) : (
        <table className="ext-agents-table small">
          <thead>
            <tr>
              <th>Имя</th>
              <th>Права</th>
              <th>Проекты</th>
              <th>Создан</th>
              <th>Использован</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {s.tokens.map((t) => (
              <tr key={t.id}>
                <td>
                  <b>{t.name}</b> <code className="muted">{t.hint}</code>
                </td>
                <td>{SCOPE_LABEL[t.scope]}</td>
                <td>{projectsLabel(t.projects, s.projects)}</td>
                <td title={t.createdAt}>{relativeTime(t.createdAt)}</td>
                <td title={t.lastUsedAt ?? ''}>{t.lastUsedAt ? relativeTime(t.lastUsedAt) : 'ещё нет'}</td>
                <td>
                  <button
                    type="button"
                    className="btn small ghost"
                    disabled={busy}
                    onClick={() => void revoke(t.id, t.name)}
                  >
                    Отозвать
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {!created && <code className="ext-agents-cmd muted">{command}</code>}

      <h3 className="small">Доступ</h3>
      <label className="settings-toggle small">
        <input
          type="checkbox"
          checked={s.allowRemote}
          disabled={busy}
          onChange={(e) => void run('/api/external-agents/settings', 'POST', { allowRemote: e.target.checked })}
        />
        Пускать из LAN и Tailscale (через удалённый вход панели). Выключено — только с этого ПК (localhost).
      </label>
      {s.allowRemote &&
        (s.remoteEnabled ? (
          s.remoteUrls.length > 0 && <p className="muted small">Адрес в сети: {s.remoteUrls.map((u) => <code key={u}>{u} </code>)}</p>
        ) : (
          <p className="muted small">Удалённый вход панели выключен: из сети подключиться не выйдет, пока его не включить.</p>
        ))}
    </section>
  );
}
