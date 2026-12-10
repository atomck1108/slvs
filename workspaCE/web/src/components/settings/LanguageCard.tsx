import { useEffect, useState } from 'react';
import { api, errorText } from '../../api.ts';
import { loadLang, setLang, t, useLang, type Lang } from '../../i18n/index.ts';

type Choice = 'system' | Lang;

/**
 * Language of the panel and of the agents' replies: `ui.lang` in the app config (the server keeps it,
 * all devices share it). «System» removes the key — the language follows the system locale.
 */
export function LanguageCard() {
  const lang = useLang();
  const [choice, setChoice] = useState<Choice | null>(null);
  const [system, setSystem] = useState<Lang | null>(null);
  const [msg, setMsg] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    void fetch('/api/lang')
      .then((r) => (r.ok ? (r.json() as Promise<{ setting: Lang | null; system: Lang }>) : null))
      .then((v) => {
        if (!alive || !v) return;
        setChoice(v.setting ?? 'system');
        setSystem(v.system);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  const pick = async (c: Choice) => {
    setMsg(null);
    const prev = choice;
    setChoice(c);
    try {
      await api('/api/settings/app', { json: { 'ui.lang': c === 'system' ? null : c } });
      if (c !== 'system') setLang(c);
      else await loadLang();
    } catch (e) {
      setChoice(prev);
      setMsg(errorText(e));
    }
  };

  const options: { id: Choice; label: string }[] = [
    { id: 'system', label: system ? t('settings.lang.systemIs', { lang: t(system === 'ru' ? 'settings.lang.ru' : 'settings.lang.en') }) : t('settings.lang.system') },
    { id: 'ru', label: t('settings.lang.ru') },
    { id: 'en', label: t('settings.lang.en') },
  ];

  return (
    <section className="card" lang={lang}>
      <div className="card-title">{t('settings.lang.title')}</div>
      <p className="muted small">{t('settings.lang.hint')}</p>
      <div className="theme-pick">
        {options.map((o) => (
          <button
            key={o.id}
            type="button"
            className={`btn small${o.id === choice ? ' primary' : ''}`}
            aria-pressed={o.id === choice}
            disabled={choice === null}
            onClick={() => void pick(o.id)}
          >
            {o.label}
          </button>
        ))}
      </div>
      {msg && <p className="small error">{msg}</p>}
    </section>
  );
}
