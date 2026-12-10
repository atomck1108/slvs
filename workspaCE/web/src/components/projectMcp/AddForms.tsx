import { useState } from 'react';
import { errorText } from '../../api.ts';
import { t } from '../../i18n/index.ts';
import { skillAddBody } from './mcpLogic.ts';

export function AddServer({ busy, onAdd, onImport }: { busy: boolean; onAdd: (b: Record<string, unknown>) => void; onImport: (source: string) => void }) {
  const [name, setName] = useState('');
  const [def, setDef] = useState('{\n  "command": "",\n  "args": [],\n  "env": { "TOKEN": "${env:MY_TOKEN}" }\n}');
  const [note, setNote] = useState('');
  const [bad, setBad] = useState<string | null>(null);
  const submit = () => {
    try {
      const definition = JSON.parse(def) as Record<string, unknown>;
      setBad(null);
      onAdd({ name, definition, note });
    } catch (e) {
      setBad(t('integrations.mcpAdd.notJson', { error: errorText(e) }));
    }
  };
  return (
    <details className="mcp-kind">
      <summary>
        <b>{t('integrations.mcpAdd.title')}</b>
      </summary>
      <label className="mcp-field">
        {t('integrations.mcpAdd.name')}{' '}
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
      </label>
      <label className="mcp-field">
        {t('integrations.mcpAdd.definition')} <code>{`\${env:${t('integrations.mcpAdd.envName')}}`}</code>{t('integrations.mcpAdd.definitionEnd')}
        <textarea
          rows={6}
          value={def}
          onChange={(e) => setDef(e.target.value)}
        />
      </label>
      <label className="mcp-field">
        {t('integrations.mcpAdd.note')}{' '}
        <input
          value={note}
          onChange={(e) => setNote(e.target.value)}
        />
      </label>
      {bad && <div className="banner error">{bad}</div>}
      <div className="dialog-actions">
        <button
          type="button"
          className="btn ghost small"
          disabled={busy}
          onClick={() => onImport('cursor')}
        >
          {t('integrations.mcpAdd.fromCursor')}
        </button>
        <button
          type="button"
          className="btn ghost small"
          disabled={busy}
          onClick={() => onImport('claude')}
        >
          {t('integrations.mcpAdd.fromClaude')}
        </button>
        <button
          type="button"
          className="btn primary small"
          disabled={busy || !name.trim()}
          onClick={submit}
        >
          {t('integrations.mcpAdd.checkAdd')}
        </button>
      </div>
    </details>
  );
}

export function AddSkill({ busy, onAdd }: { busy: boolean; onAdd: (b: Record<string, unknown>) => void }) {
  const [url, setUrl] = useState('');
  const [path, setPath] = useState('');
  const [ref, setRef] = useState('');
  const [name, setName] = useState('');
  const local = url.startsWith('/');
  return (
    <details>
      <summary className="small">{t('integrations.mcpAdd.addSkill')}</summary>
      <label className="mcp-field small">
        {t('integrations.mcpAdd.skillSource')}{' '}
        <input
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          placeholder={t('integrations.mcpAdd.skillPlaceholder')}
        />
      </label>
      {!local && (
        <>
          <label className="mcp-field small">
            {t('integrations.mcpAdd.skillPath')}{' '}
            <input
              value={path}
              onChange={(e) => setPath(e.target.value)}
            />
          </label>
          <label className="mcp-field small">
            {t('integrations.mcpAdd.skillRef')}{' '}
            <input
              value={ref}
              onChange={(e) => setRef(e.target.value)}
            />
          </label>
        </>
      )}
      <label className="mcp-field small">
        {t('integrations.mcpAdd.skillName')}{' '}
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
      </label>
      <div className="dialog-actions">
        <button
          type="button"
          className="btn primary small"
          disabled={busy || !url.trim()}
          onClick={() => onAdd(skillAddBody({ url, path, ref, name }))}
        >
          {t('integrations.mcpAdd.checkAdd')}
        </button>
      </div>
    </details>
  );
}
