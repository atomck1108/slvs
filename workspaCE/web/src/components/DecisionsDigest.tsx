import { useCallback, useEffect, useState } from 'react';
import type { OwnerQuestion, ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { t } from '../i18n/index.ts';

/** Разрешение и слияние защищённых путей — кнопками «Разрешить»/«Отклонить». */
const buttons = (q: OwnerQuestion) => q.target.kind === 'permit' || q.target.kind === 'protected';

/**
 * Вопросы карточки «Нужны решения (N)» (`board/decisions.rs`): на каждый — ответ прямо здесь.
 * Пункт плана и задача — текстом (уходит в пункт или сообщением агенту), разрешение — кнопками.
 */
export function DigestQuestions({ digest }: { digest: string }) {
  const [list, setList] = useState<OwnerQuestion[] | null>(null);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const r = await api<{ questions: OwnerQuestion[] }>(`/api/decisions?digest=${encodeURIComponent(digest)}`);
      setList(r.questions);
    } catch (e) {
      setError(errorText(e));
    }
  }, [digest]);

  useEffect(() => {
    void load();
  }, [load]);

  const answer = async (q: OwnerQuestion, decision?: 'allow' | 'deny' | 'dismiss') => {
    setBusy(q.id);
    setError(null);
    try {
      const id = encodeURIComponent(q.id);
      if (decision === 'dismiss') await api(`/api/decisions/${id}/dismiss`, { method: 'POST' });
      else await api(`/api/decisions/${id}/answer`, { json: { text: drafts[q.id] ?? '', decision, by: 'ui' } });
      await load();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  if (list === null) return <span className="muted small">{error ?? t('common.loading')}</span>;
  return (
    <div className="digest">
      {list.map((q) => (
        <div
          key={q.id}
          className={`digest-q${q.answered !== null ? ' done' : ''}`}
        >
          <div className="digest-title small">{q.title}</div>
          <div className="digest-text">{q.text}</div>
          {q.answered !== null ? (
            <div className="muted small">{t('stats.decisions.answer')}: {q.answered}</div>
          ) : (
            <div className="digest-answer">
              <input
                type="text"
                placeholder={buttons(q) ? t('stats.decisions.denyReason') : t('stats.decisions.answer')}
                value={drafts[q.id] ?? ''}
                disabled={busy === q.id}
                onChange={(e) => setDrafts({ ...drafts, [q.id]: e.target.value })}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && !buttons(q) && (drafts[q.id] ?? '').trim()) void answer(q);
                }}
              />
              {buttons(q) ? (
                <>
                  <button
                    className="btn primary small"
                    disabled={busy === q.id}
                    onClick={() => void answer(q, 'allow')}
                  >
                    {t('stats.decisions.allow')}
                  </button>
                  <button
                    className="btn ghost small"
                    disabled={busy === q.id}
                    onClick={() => void answer(q, 'deny')}
                  >
                    {t('stats.decisions.deny')}
                  </button>
                </>
              ) : (
                <>
                  <button
                    className="btn primary small"
                    disabled={busy === q.id || !(drafts[q.id] ?? '').trim()}
                    onClick={() => void answer(q)}
                  >
                    {t('stats.decisions.reply')}
                  </button>
                  <button
                    className="btn ghost small"
                    disabled={busy === q.id}
                    title={t('stats.decisions.dismissHint')}
                    onClick={() => void answer(q, 'dismiss')}
                  >
                    {t('stats.decisions.dismiss')}
                  </button>
                </>
              )}
            </div>
          )}
        </div>
      ))}
      {error && <div className="small error-text">{error}</div>}
    </div>
  );
}

/** «Вопросы владельцу»: окно, за которое вопросы куратора и агентов собираются в одну карточку. */
export function DecisionsCard({ project, onSaved }: { project: ProjectSettings; onSaved: (i: SettingsInfo) => void }) {
  const raw = (project as unknown as Record<string, unknown>).decisions as { batchSeconds?: number } | undefined;
  const init = typeof raw?.batchSeconds === 'number' ? String(raw.batchSeconds) : '';
  const [secs, setSecs] = useState(init);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const save = async () => {
    setBusy(true);
    setNote(null);
    try {
      const n = Number.parseInt(secs.trim(), 10);
      const next = await api<SettingsInfo>(`/api/settings/projects/${project.id}`, {
        method: 'PUT',
        json: { name: project.name, decisions: Number.isFinite(n) && n >= 0 ? { batchSeconds: Math.min(n, 3600) } : null },
      });
      onSaved(next);
      setNote(t('stats.visual.savedNow'));
    } catch (e) {
      setNote(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <div className="card-title">{t('stats.decisions.title')}</div>
      <p className="muted small">
        {t('stats.decisions.intro')}
      </p>
      <div className="settings-inline">
        <label className="field">
          <span>{t('stats.decisions.window')}</span>
          <input
            type="number"
            min={0}
            max={3600}
            placeholder="120"
            value={secs}
            onChange={(e) => setSecs(e.target.value)}
          />
          <small className="muted">{t('stats.decisions.zero')}</small>
        </label>
        <button
          type="button"
          className="btn small primary"
          disabled={busy || secs === init}
          onClick={() => void save()}
        >
          {t('common.save')}
        </button>
        {note && <span className="small muted">{note}</span>}
      </div>
    </section>
  );
}
