import { useState } from 'react';
import { errorText } from '../../api.ts';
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
      setBad(`Определение — не JSON: ${errorText(e)}`);
    }
  };
  return (
    <details className="mcp-kind">
      <summary>
        <b>Добавить сервер или импортировать</b>
      </summary>
      <label className="mcp-field">
        Имя:{' '}
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
      </label>
      <label className="mcp-field">
        Определение (формат Claude Code; секреты — <code>{'${env:ИМЯ}'}</code>):
        <textarea
          rows={6}
          value={def}
          onChange={(e) => setDef(e.target.value)}
        />
      </label>
      <label className="mcp-field">
        Заметка:{' '}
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
          Из Cursor
        </button>
        <button
          type="button"
          className="btn ghost small"
          disabled={busy}
          onClick={() => onImport('claude')}
        >
          Из Claude
        </button>
        <button
          type="button"
          className="btn primary small"
          disabled={busy || !name.trim()}
          onClick={submit}
        >
          Проверить и добавить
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
      <summary className="small">Добавить скилл</summary>
      <label className="mcp-field small">
        git (https) или папка на диске:{' '}
        <input
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          placeholder="https://github.com/… или /home/…/my-skill"
        />
      </label>
      {!local && (
        <>
          <label className="mcp-field small">
            Путь в репозитории:{' '}
            <input
              value={path}
              onChange={(e) => setPath(e.target.value)}
            />
          </label>
          <label className="mcp-field small">
            Ветка, тег или коммит:{' '}
            <input
              value={ref}
              onChange={(e) => setRef(e.target.value)}
            />
          </label>
        </>
      )}
      <label className="mcp-field small">
        Имя (необязательно):{' '}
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
          Проверить и добавить
        </button>
      </div>
    </details>
  );
}
