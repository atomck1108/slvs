import { t, tMap } from '../../i18n/index.ts';

export type Theme = 'system' | 'light' | 'dark';
const THEMES: Theme[] = ['system', 'light', 'dark'];
const THEME_LABEL = tMap<Theme>({ system: 'settings.theme.system', light: 'settings.theme.light', dark: 'settings.theme.dark' });

/** Тема оформления: своя у каждого устройства и браузера (localStorage), сервер её не хранит. */
export function ThemeCard({ theme, onTheme }: { theme: Theme; onTheme: (t: Theme) => void }) {
  return (
    <section className="card">
      <div className="card-title">{t('settings.theme.title')}</div>
      <p className="muted small">{t('settings.theme.hint')}</p>
      <div className="theme-pick">
        {THEMES.map((id) => (
          <button
            key={id}
            type="button"
            className={`btn small${id === theme ? ' primary' : ''}`}
            aria-pressed={id === theme}
            onClick={() => onTheme(id)}
          >
            {THEME_LABEL[id]}
          </button>
        ))}
      </div>
    </section>
  );
}
