import { useCallback, useEffect, useState } from 'react';
import type { SecretFileResult, SecretFileView } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { t } from '../i18n/index.ts';

/**
 * Форма секретного файла (`secret_files.rs`): модель назвала путь и поля, значения вводит владелец.
 * Значения живут только в этой форме до «Сохранить»: уходят серверу одним запросом и сразу стираются.
 */
export function SecretFileForm({ id, onDone }: { id: string; onDone: (note: string) => void }) {
  const [view, setView] = useState<SecretFileView | null>(null);
  const [values, setValues] = useState<Record<string, string>>({});
  const [overwrite, setOverwrite] = useState(false);
  const [exclude, setExclude] = useState(true);
  const [outside, setOutside] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setView(await api<SecretFileView>(`/api/secret-files/${encodeURIComponent(id)}`));
    } catch (e) {
      setError(errorText(e));
    }
  }, [id]);

  useEffect(() => {
    void load();
    // Ушли с карточки — введённое не держим.
    return () => setValues({});
  }, [load]);

  if (view === null) return <span className="muted small">{error ?? t('common.loading')}</span>;
  const r = view.request;
  const raw = r.format === 'raw';
  const needExclude = view.git.inRepo && !view.git.ignored;
  const filled = Object.values(values).some((v) => v !== '');
  const blocked = (view.outsideHome && !outside) || (raw && view.exists && !overwrite) || !filled;

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      const res = await api<SecretFileResult>(`/api/secret-files/${encodeURIComponent(id)}/save`, {
        json: { values, overwrite, exclude: needExclude && exclude, outsideHome: outside, by: 'ui' },
      });
      setValues({});
      onDone(t('board.secret.saved', { bytes: res.bytes, keys: res.written.join(', ') }));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const decline = async () => {
    setBusy(true);
    setError(null);
    try {
      await api(`/api/secret-files/${encodeURIComponent(id)}/decline`, { method: 'POST' });
      setValues({});
      onDone(t('board.secret.declined'));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      className="secret-form"
      autoComplete="off"
      onSubmit={(e) => {
        e.preventDefault();
        if (!blocked && !busy) void save();
      }}
    >
      <div className="secret-path">
        <span className="muted small">{t('board.secret.path')}</span> <code>{r.path}</code>
      </div>
      <div className="muted small">{t('board.secret.asks', { who: r.origin, format: r.format })}</div>
      {r.note && <div className="secret-note">{r.note}</div>}
      {view.exists && <div className="secret-warn small">{raw ? t('board.secret.existsRaw') : t('board.secret.existsMerge')}</div>}
      {needExclude && <div className="secret-warn small">{view.git.tracked ? t('board.secret.gitTracked') : t('board.secret.gitWarn')}</div>}
      {view.outsideHome && <div className="secret-warn small">{t('board.secret.outsideHome')}</div>}
      {r.fields.map((f) => (
        <label
          key={f.name}
          className="secret-field"
        >
          <span className="small">
            {f.label ? `${f.label} · ` : ''}
            <code>{f.name}</code>
          </span>
          {raw || f.multiline ? (
            <textarea
              rows={raw ? 6 : 3}
              spellCheck={false}
              autoComplete="off"
              value={values[f.name] ?? ''}
              disabled={busy}
              placeholder={f.hint ?? (raw ? t('board.secret.rawHint') : t('board.secret.emptyKeeps'))}
              onChange={(e) => setValues({ ...values, [f.name]: e.target.value })}
            />
          ) : (
            <input
              type="password"
              autoComplete="new-password"
              spellCheck={false}
              value={values[f.name] ?? ''}
              disabled={busy}
              placeholder={f.hint ?? t('board.secret.emptyKeeps')}
              onChange={(e) => setValues({ ...values, [f.name]: e.target.value })}
            />
          )}
        </label>
      ))}
      {raw && view.exists && (
        <label className="secret-check small">
          <input
            type="checkbox"
            checked={overwrite}
            onChange={(e) => setOverwrite(e.target.checked)}
          />
          {t('board.secret.overwrite')}
        </label>
      )}
      {needExclude && !view.git.tracked && (
        <label className="secret-check small">
          <input
            type="checkbox"
            checked={exclude}
            onChange={(e) => setExclude(e.target.checked)}
          />
          {t('board.secret.exclude')}
        </label>
      )}
      {view.outsideHome && (
        <label className="secret-check small">
          <input
            type="checkbox"
            checked={outside}
            onChange={(e) => setOutside(e.target.checked)}
          />
          {t('board.secret.confirmOutside')}
        </label>
      )}
      <div className="approval-actions">
        <button
          type="submit"
          className="btn primary small"
          disabled={busy || blocked}
        >
          {t('common.save')}
        </button>
        <button
          type="button"
          className="btn ghost small"
          disabled={busy}
          onClick={() => void decline()}
        >
          {t('board.approvals.deny')}
        </button>
      </div>
      <div className="muted small">{t('board.secret.private')}</div>
      {error && <div className="small error-text">{error}</div>}
    </form>
  );
}
