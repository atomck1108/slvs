import { useEffect, useMemo, useRef, useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { WarmStatusLine } from './McpTasksCard.tsx';

/**
 * «Разрешения» проекта: общая библиотека шаблонов (по категориям, с поиском), галочки по одной и
 * целыми категориями, свои записи для всех проектов, выученные из решений куратора правила.
 * И «Тёплая сборка» worktree задач. Сервер: `board/permit_library/`, `board/warm/`.
 * Всё это действует без перезапуска панели.
 */

type Risk = 'read' | 'write' | 'delete' | 'publish' | 'network' | 'danger';
type EntryState = 'on' | 'off' | 'builtin' | 'danger';

interface PermEntry {
  id: string;
  category: string;
  sub?: string;
  pattern: string;
  description: string;
  risk: Risk;
  source: string;
  state: EntryState;
  reason: string | null;
  hidden: boolean;
  custom: boolean;
}

interface PermView {
  projectId: string;
  git: 'ask' | 'merge';
  autonomy: boolean;
  categories: string[];
  entries: PermEntry[];
  learned: string[];
  suggestAfter: number;
  /** «Разрешать всегда» из чата: части команд Bash и инструменты целиком (держит менеджер сессий). */
  chatRules?: { bash: string[]; tools: string[] };
  stored: boolean;
}

const RISK_LABEL: Record<Risk, string> = {
  read: 'чтение',
  write: 'запись',
  delete: 'удаление',
  publish: 'публикация',
  network: 'сеть',
  danger: 'опасно',
};
const RISKS: Risk[] = ['read', 'write', 'delete', 'network', 'publish'];

function enabledIds(v: PermView): string[] {
  return v.entries.filter((e) => e.state === 'on').map((e) => e.id);
}

function CategoryBox({ entries, onToggle, busy }: { entries: PermEntry[]; onToggle: (on: boolean) => void; busy: boolean }) {
  const ref = useRef<HTMLInputElement>(null);
  // Массово включается только то, что можно включить массово: без публикации и опасного.
  const bulkable = entries.filter((e) => (e.state === 'on' || e.state === 'off') && e.risk !== 'publish');
  const on = bulkable.filter((e) => e.state === 'on').length;
  const all = bulkable.length > 0 && on === bulkable.length;
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = on > 0 && !all;
  }, [on, all]);
  return (
    <input
      ref={ref}
      type="checkbox"
      aria-label="вся категория"
      checked={all}
      disabled={busy || bulkable.length === 0}
      onClick={(e) => e.stopPropagation()}
      onChange={() => onToggle(!all)}
    />
  );
}

export function PermissionsCard({ projectId }: { projectId: string }) {
  const [v, setV] = useState<PermView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [query, setQuery] = useState('');
  const [showHidden, setShowHidden] = useState(false);
  const [draft, setDraft] = useState({ pattern: '', category: '', description: '', risk: 'write' as Risk, enable: true });
  const [editing, setEditing] = useState<string | null>(null);
  const url = `/api/settings/projects/${encodeURIComponent(projectId)}/permissions`;

  const run = async (f: () => Promise<PermView | void>) => {
    setBusy(true);
    setError(null);
    try {
      const next = await f();
      setV(next ?? (await api<PermView>(url)));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    void run(() => api<PermView>(url));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projectId]);

  const groups = useMemo(() => {
    if (!v) return [];
    const q = query.trim().toLowerCase();
    const match = (e: PermEntry) =>
      (showHidden || !e.hidden) && (!q || `${e.pattern} ${e.description} ${e.category} ${e.sub ?? ''} ${e.source}`.toLowerCase().includes(q));
    const cats = [...v.categories, ...v.entries.map((e) => e.category).filter((c) => !v.categories.includes(c))];
    return [...new Set(cats)].map((c) => ({ category: c, entries: v.entries.filter((e) => e.category === c && match(e)) })).filter((g) => g.entries.length > 0);
  }, [v, query, showHidden]);

  if (!v) {
    return (
      <section className="card">
        <div className="card-title">Разрешения</div>
        {error ? <div className="banner error">{error}</div> : <p className="muted small">Загружаю…</p>}
      </section>
    );
  }

  const toggle = (e: PermEntry) => {
    const on = e.state !== 'on';
    if (on && e.risk === 'publish' && v.git === 'ask' && !confirm(`У проекта git «ask»: публикацию решает владелец. Разрешить «${e.pattern}» без вопроса?`)) return;
    const ids = enabledIds(v).filter((x) => x !== e.id);
    if (on) ids.push(e.id);
    void run(() => api<PermView>(url, { method: 'PUT', json: { allow: ids } }));
  };
  const bulk = (body: Record<string, unknown>) => run(() => api<PermView>(`${url}/bulk`, { json: body }));
  const addCustom = () =>
    run(async () => {
      await api(`/api/settings/permission-library`, { json: { ...draft, id: editing ?? undefined, projectId, enable: !editing && draft.enable } });
      setDraft({ pattern: '', category: '', description: '', risk: 'write', enable: true });
      setEditing(null);
    });
  const removeCustom = (e: PermEntry) => {
    if (!confirm(`Удалить «${e.pattern}» из библиотеки? У всех проектов эта запись снимется.`)) return;
    void run(async () => {
      await api(`/api/settings/permission-library/${encodeURIComponent(e.id)}`, { method: 'DELETE' });
    });
  };
  const hide = (e: PermEntry, hidden: boolean) =>
    run(async () => {
      await api(`/api/settings/permission-library/${encodeURIComponent(e.id)}/hidden`, { method: 'PUT', json: { hidden } });
    });

  return (
    <section className="card perms">
      <div className="card-title">Разрешения</div>
      <p className="muted small">
        Библиотека общая для всех проектов. Отмеченное разрешается без вопроса — до куратора и владельца, с журналом. Команды и пути — сразу, для новых запросов;
        инструменты MCP и поиск в сети уходят в allowedTools новых сессий, идущие сессии для них нужно перезапустить. Опасное не разрешается никогда; публикацию — только
        по одной записи{v.git === 'ask' ? ' (у проекта git «ask»: подумайте дважды)' : ''}. Серые отметки — уже разрешено панелью, снять их здесь нельзя.
      </p>
      {!v.stored && <div className="banner">Настройки проектов ещё в старом конфиге: сохраните страницу один раз, чтобы включать разрешения.</div>}
      <div className="perms-bar">
        <input
          type="search"
          placeholder="Поиск: cargo, push, mcp…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <button
          type="button"
          className="btn small"
          disabled={busy}
          onClick={() => void bulk({ on: true, safe: true })}
          title="Чтение и правки всех категорий; без публикации, сети и удаления"
        >
          Разрешить всё безопасное
        </button>
        <button
          type="button"
          className="btn ghost small"
          disabled={busy}
          onClick={() => void bulk({ on: false })}
        >
          Снять все
        </button>
        <label className="settings-toggle small">
          <input
            type="checkbox"
            checked={showHidden}
            onChange={(e) => setShowHidden(e.target.checked)}
          />
          <span>скрытые</span>
        </label>
      </div>
      {error && <div className="banner error">{error}</div>}
      {groups.map((g) => {
        const on = g.entries.filter((e) => e.state === 'on' || e.state === 'builtin').length;
        return (
          <details
            key={g.category}
            className="perms-cat"
            open={query.trim() !== ''}
          >
            <summary>
              <CategoryBox
                entries={g.entries}
                busy={busy}
                onToggle={(next) => void bulk({ on: next, category: g.category })}
              />
              <span className="perms-cat-name">{g.category}</span>
              <span className="muted small">
                {on} из {g.entries.length}
              </span>
            </summary>
            <ul className="perms-list">
              {g.entries.map((e) => (
                <li
                  key={e.id}
                  className={`perms-row${e.state === 'danger' || e.state === 'builtin' ? ' locked' : ''}${e.hidden ? ' hidden-entry' : ''}`}
                >
                  <input
                    type="checkbox"
                    aria-label={e.pattern}
                    checked={e.state === 'on' || e.state === 'builtin'}
                    disabled={busy || e.state === 'danger' || e.state === 'builtin'}
                    onChange={() => toggle(e)}
                  />
                  <div className="perms-main">
                    <div className="perms-line">
                      <code>{e.pattern}</code>
                      <span className={`chip tiny ${e.risk === 'publish' || e.risk === 'danger' ? 'warn' : 'muted'}`}>{RISK_LABEL[e.risk]}</span>
                      {e.sub && <span className="chip tiny muted">{e.sub}</span>}
                    </div>
                    <div className="muted small">
                      {e.description}
                      {e.reason && <> · {e.reason}</>}
                      <> · {e.source === 'custom' ? 'своя запись' : `источник: ${e.source}`}</>
                    </div>
                  </div>
                  <div className="perms-actions">
                    {e.custom ? (
                      <>
                        <button
                          type="button"
                          className="btn ghost small"
                          disabled={busy}
                          onClick={() => {
                            setEditing(e.id);
                            setDraft({ pattern: e.pattern, category: e.category, description: e.description, risk: e.risk, enable: false });
                          }}
                        >
                          Изменить
                        </button>
                        <button
                          type="button"
                          className="btn ghost small"
                          disabled={busy}
                          onClick={() => removeCustom(e)}
                        >
                          Удалить
                        </button>
                      </>
                    ) : (
                      <button
                        type="button"
                        className="btn ghost small"
                        disabled={busy}
                        onClick={() => void hide(e, !e.hidden)}
                      >
                        {e.hidden ? 'Показать' : 'Скрыть'}
                      </button>
                    )}
                  </div>
                </li>
              ))}
            </ul>
          </details>
        );
      })}
      {groups.length === 0 && <p className="muted small">Ничего не нашлось.</p>}

      <div className="perms-sub">{editing ? 'Изменить свою запись' : 'Своя запись в библиотеку'}</div>
      <p className="muted small">Синтаксис правил Claude Code: Bash(cargo test:*), Edit(&lt;worktree&gt;/**), Read(&lt;project&gt;/**), WebFetch(domain:docs.rs), mcp__сервер. Слишком широкое (Bash(*), Bash, одно git) не примется.</p>
      <div className="perms-form">
        <input
          placeholder="Bash(just build:*)"
          value={draft.pattern}
          onChange={(e) => setDraft({ ...draft, pattern: e.target.value })}
        />
        <input
          list="perm-cats"
          placeholder="Категория"
          value={draft.category}
          onChange={(e) => setDraft({ ...draft, category: e.target.value })}
        />
        <datalist id="perm-cats">
          {v.categories.map((c) => (
            <option
              key={c}
              value={c}
            />
          ))}
        </datalist>
        <input
          placeholder="Описание"
          value={draft.description}
          onChange={(e) => setDraft({ ...draft, description: e.target.value })}
        />
        <select
          value={draft.risk}
          onChange={(e) => setDraft({ ...draft, risk: e.target.value as Risk })}
        >
          {RISKS.map((r) => (
            <option
              key={r}
              value={r}
            >
              {RISK_LABEL[r]}
            </option>
          ))}
        </select>
        {!editing && (
          <label className="settings-toggle small">
            <input
              type="checkbox"
              checked={draft.enable}
              onChange={(e) => setDraft({ ...draft, enable: e.target.checked })}
            />
            <span>и включить здесь</span>
          </label>
        )}
        <button
          type="button"
          className="btn small primary"
          disabled={busy || !draft.pattern.trim()}
          onClick={() => void addCustom()}
        >
          {editing ? 'Сохранить' : 'Добавить'}
        </button>
        {editing && (
          <button
            type="button"
            className="btn ghost small"
            onClick={() => {
              setEditing(null);
              setDraft({ pattern: '', category: '', description: '', risk: 'write', enable: true });
            }}
          >
            Отмена
          </button>
        )}
      </div>

      <div className="perms-sub">Выученные правила</div>
      <p className="muted small">
        Что куратор разрешил столько раз подряд без отказов, предлагается карточкой «Разрешать всегда» в «Ждут решения». Принятые правила — здесь.
      </p>
      {v.learned.length === 0 && <p className="muted small">Пока нет.</p>}
      <ul className="perms-list">
        {v.learned.map((p) => (
          <li
            key={p}
            className="perms-row"
          >
            <code className="perms-main">{p}</code>
            <div className="perms-actions">
              <button
                type="button"
                className="btn ghost small"
                disabled={busy}
                onClick={() => void run(() => api<PermView>(`${url}/to-library`, { json: { pattern: p } }))}
              >
                В библиотеку
              </button>
              <button
                type="button"
                className="btn ghost small"
                disabled={busy}
                onClick={() => void run(() => api<PermView>(url, { method: 'PUT', json: { learned: v.learned.filter((x) => x !== p) } }))}
              >
                Убрать
              </button>
            </div>
          </li>
        ))}
      </ul>
      <label className="field">
        <span>Предлагать правило после стольких разрешений куратора</span>
        <input
          type="number"
          min={0}
          max={100}
          value={v.suggestAfter}
          onChange={(e) => void run(() => api<PermView>(url, { method: 'PUT', json: { suggestAfter: Math.max(0, Number(e.target.value) || 0) } }))}
        />
        <small className="muted">0 — не предлагать.</small>
      </label>

      <div className="perms-sub">Разрешено из чата</div>
      <p className="muted small">Что владелец разрешил кнопкой «Разрешать всегда» в карточке чата. Убранное снова будет спрашиваться.</p>
      {(v.chatRules?.bash.length ?? 0) + (v.chatRules?.tools.length ?? 0) === 0 && <p className="muted small">Пока нет.</p>}
      <ul className="perms-list">
        {[...(v.chatRules?.bash ?? []).map((r) => ({ kind: 'bash', value: r, label: `Bash: ${r}` })), ...(v.chatRules?.tools ?? []).map((r) => ({ kind: 'tools', value: r, label: r }))].map((r) => (
          <li
            key={`${r.kind}:${r.value}`}
            className="perms-row"
          >
            <code className="perms-main">{r.label}</code>
            <div className="perms-actions">
              <button
                type="button"
                className="btn ghost small"
                disabled={busy}
                onClick={() => void run(() => api<PermView>(`${url}/chat-rules/remove`, { json: { kind: r.kind, value: r.value } }))}
              >
                Убрать
              </button>
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** «Тёплая сборка» worktree задач: своё CARGO_TARGET_DIR, копии node_modules и .godot, команды подготовки. */
export function WarmBuildCard({ project, onSaved }: { project: ProjectSettings; onSaved: (i: SettingsInfo) => void }) {
  const raw = project as unknown as Record<string, unknown>;
  const init = () => ({
    warm: raw.warmBuild === 'off' ? 'off' : 'auto',
    commands: Array.isArray(raw.prepareCommands) ? (raw.prepareCommands as string[]).join('\n') : '',
    timeout: typeof raw.prepareTimeoutSecs === 'number' ? String(raw.prepareTimeoutSecs) : '',
    cap: typeof raw.warmCacheMaxGb === 'number' ? String(raw.warmCacheMaxGb) : '',
    setup: raw.worktreeSetup ? JSON.stringify(raw.worktreeSetup, null, 2) : '',
  });
  const [d, setD] = useState(init);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const dirty = JSON.stringify(d) !== JSON.stringify(init());
  const save = async () => {
    setBusy(true);
    setNote(null);
    try {
      const commands = d.commands
        .split('\n')
        .map((x) => x.trim())
        .filter(Boolean);
      const setup: unknown = d.setup.trim() ? JSON.parse(d.setup) : null;
      const next = await api<SettingsInfo>(`/api/settings/projects/${project.id}`, {
        method: 'PUT',
        json: {
          name: project.name,
          warmBuild: d.warm === 'off' ? 'off' : null,
          prepareCommands: commands.length ? commands : null,
          prepareTimeoutSecs: d.timeout.trim() ? Number(d.timeout) : null,
          warmCacheMaxGb: d.cap.trim() ? Number(d.cap) : null,
          worktreeSetup: setup,
        },
      });
      onSaved(next);
      setNote('Сохранено · действует с запуска следующей задачи');
    } catch (e) {
      setNote(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <div className="card-title">Тёплая сборка задач</div>
      <p className="muted small">
        Новый worktree задачи не собирается с нуля: у Rust — свой CARGO_TARGET_DIR, засеянный из target основного дерева; у Node — копия node_modules; у Godot — кэш импорта
        .godot. Копии делаются с reflink, где диск его умеет. Кэш задачи после её закрытия становится базой для следующей.
      </p>
      <WarmStatusLine projectId={project.id} />
      <label className="field">
        <span>Прогрев</span>
        <select
          value={d.warm}
          onChange={(e) => setD({ ...d, warm: e.target.value })}
        >
          <option value="auto">авто — окружение и копии кэшей</option>
          <option value="off">выключен — как раньше</option>
        </select>
      </label>
      <label className="field wide">
        <span>Команды подготовки (по одной в строке)</span>
        <textarea
          rows={3}
          placeholder="yarn install --offline --frozen-lockfile"
          value={d.commands}
          onChange={(e) => setD({ ...d, commands: e.target.value })}
        />
        <small className="muted">Панель выполнит их один раз в новом worktree до запуска агента; ошибка не мешает агенту, итог — в журнале задачи.</small>
      </label>
      <label className="field wide">
        <span>Подготовка worktree (JSON)</span>
        <textarea
          rows={4}
          placeholder={'{ "copy": [".env"], "install": [{ "lock": "bun.lock", "run": "bun install --frozen-lockfile" }], "repos": { "server": { "copy": ["config/config.yml"] } } }'}
          value={d.setup}
          onChange={(e) => setD({ ...d, setup: e.target.value })}
        />
        <small className="muted">
          link / copy — игнорируемые git файлы основной копии (конфиги, .env), ссылкой или копией; install — команда в папке lock-файла, только когда он изменился. В repos — своё для
          репозитория.
        </small>
      </label>
      <div className="settings-inline">
        <label className="field">
          <span>Таймаут команд, с</span>
          <input
            type="number"
            min={10}
            placeholder="600"
            value={d.timeout}
            onChange={(e) => setD({ ...d, timeout: e.target.value })}
          />
        </label>
        <label className="field">
          <span>Предел кэша сборки, ГБ</span>
          <input
            type="number"
            min={0}
            step={1}
            placeholder="20"
            value={d.cap}
            onChange={(e) => setD({ ...d, cap: e.target.value })}
          />
        </label>
      </div>
      <div className="settings-inline">
        <button
          type="button"
          className="btn small primary"
          disabled={busy || !dirty}
          onClick={() => void save()}
        >
          Сохранить
        </button>
        {note && <span className="small muted">{note}</span>}
      </div>
    </section>
  );
}
