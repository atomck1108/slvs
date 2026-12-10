import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../api.ts';
import { SCOPE_LABEL, mcpAddCommand, projectsLabel, type ExternalScope, type ExternalStatus } from '../externalAgents.ts';
import { relativeTime } from '../format.ts';
import { t } from '../i18n/index.ts';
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
        <div className="card-title">{t('integrations.external.title')}</div>
        <p className="muted small">{error ? t('integrations.external.unavailable', { error }) : t('common.loading')}</p>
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
    if (!confirm(t('integrations.external.confirmRevoke', { name: tokenName }))) return;
    await run(`/api/external-agents/tokens/${encodeURIComponent(id)}`, 'DELETE');
    if (created?.item.id === id) setCreated(null);
    setTick((x) => x + 1);
  };
  const command = created ? mcpAddCommand(s.url, created.token) : mcpAddCommand(s.url, t('integrations.external.tokenPlaceholder'));
  const copy = () => {
    void navigator.clipboard?.writeText(command).then(() => setCopied(true));
  };
  const toggleProject = (id: string, on: boolean) => setProjects((list) => (on ? [...list, id] : list.filter((p) => p !== id)));

  return (
    <section className="card ext-agents-card">
      <div className="card-title">
        {t('integrations.external.title')}
        <span className={`chip tiny ${s.tokens.length ? 'ok' : 'muted'}`}>{s.tokens.length ? t('integrations.external.tokenCount', { n: s.tokens.length }) : t('integrations.external.noTokens')}</span>
      </div>
      <p className="muted small">
        {t('integrations.external.intro')}
      </p>

      <h3 className="small">{t('integrations.external.newToken')}</h3>
      <div className="ext-agents-form">
        <label className="field">
          <span>{t('integrations.providers.name')}</span>
          <input
            value={name}
            maxLength={60}
            placeholder="claude-terminal"
            onChange={(e) => setName(e.target.value)}
          />
        </label>
        <label className="field">
          <span>{t('integrations.external.scope')}</span>
          <select
            value={scope}
            onChange={(e) => setScope(e.target.value as ExternalScope)}
          >
            <option value="read">{t('integrations.external.optRead')}</option>
            <option value="manage">{t('integrations.external.optManage')}</option>
          </select>
        </label>
      </div>
      {s.projects.length > 1 && (
        <div className="settings-inline small ext-agents-projects">
          <span className="muted">{t('integrations.external.projectsHint')}</span>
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
          {t('integrations.external.create')}
        </button>
        {note && <span className="small warn-text">{note}</span>}
      </div>

      {created && (
        <div className="banner ext-agents-created">
          <p className="small">
            {t('integrations.external.created1', { name: created.item.name, scope: SCOPE_LABEL[created.item.scope] })} <b>{t('integrations.external.created2')}</b>{' '}
            {t('integrations.external.created3')}
          </p>
          <code className="ext-agents-cmd">{command}</code>
          <div className="settings-inline">
            <button
              type="button"
              className="btn small"
              onClick={copy}
            >
              {copied ? t('common.copied') : t('integrations.external.copyCommand')}
            </button>
            <button
              type="button"
              className="btn small ghost"
              onClick={() => setCreated(null)}
            >
              {t('common.hide')}
            </button>
          </div>
        </div>
      )}

      <h3 className="small">{t('integrations.external.tokens')}</h3>
      {s.tokens.length === 0 ? (
        <p className="muted small">{t('integrations.external.noneYet')}</p>
      ) : (
        <table className="ext-agents-table small">
          <thead>
            <tr>
              <th>{t('integrations.providers.name')}</th>
              <th>{t('integrations.external.scope')}</th>
              <th>{t('integrations.external.colProjects')}</th>
              <th>{t('integrations.external.colCreated')}</th>
              <th>{t('integrations.external.colUsed')}</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {s.tokens.map((tok) => (
              <tr key={tok.id}>
                <td>
                  <b>{tok.name}</b> <code className="muted">{tok.hint}</code>
                </td>
                <td>{SCOPE_LABEL[tok.scope]}</td>
                <td>{projectsLabel(tok.projects, s.projects)}</td>
                <td title={tok.createdAt}>{relativeTime(tok.createdAt)}</td>
                <td title={tok.lastUsedAt ?? ''}>{tok.lastUsedAt ? relativeTime(tok.lastUsedAt) : t('integrations.external.notYet')}</td>
                <td>
                  <button
                    type="button"
                    className="btn small ghost"
                    disabled={busy}
                    onClick={() => void revoke(tok.id, tok.name)}
                  >
                    {t('integrations.external.revoke')}
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {!created && <code className="ext-agents-cmd muted">{command}</code>}

      <h3 className="small">{t('integrations.external.access')}</h3>
      <label className="settings-toggle small">
        <input
          type="checkbox"
          checked={s.allowRemote}
          disabled={busy}
          onChange={(e) => void run('/api/external-agents/settings', 'POST', { allowRemote: e.target.checked })}
        />
        {t('integrations.external.allowRemote')}
      </label>
      {s.allowRemote &&
        (s.remoteEnabled ? (
          s.remoteUrls.length > 0 && <p className="muted small">{t('integrations.external.remoteUrl')} {s.remoteUrls.map((u) => <code key={u}>{u} </code>)}</p>
        ) : (
          <p className="muted small">{t('integrations.external.remoteOff')}</p>
        ))}
    </section>
  );
}
