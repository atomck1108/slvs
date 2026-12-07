export type Theme = 'system' | 'light' | 'dark';
const THEMES: { id: Theme; label: string }[] = [
  { id: 'system', label: 'Как в системе' },
  { id: 'light', label: 'Светлая' },
  { id: 'dark', label: 'Тёмная' },
];

/** Тема оформления: своя у каждого устройства и браузера (localStorage), сервер её не хранит. */
export function ThemeCard({ theme, onTheme }: { theme: Theme; onTheme: (t: Theme) => void }) {
  return (
    <section className="card">
      <div className="card-title">Тема</div>
      <p className="muted small">Своя на каждом устройстве: телефон и ПК выбирают отдельно.</p>
      <div className="theme-pick">
        {THEMES.map((t) => (
          <button
            key={t.id}
            type="button"
            className={`btn small${t.id === theme ? ' primary' : ''}`}
            aria-pressed={t.id === theme}
            onClick={() => onTheme(t.id)}
          >
            {t.label}
          </button>
        ))}
      </div>
    </section>
  );
}
