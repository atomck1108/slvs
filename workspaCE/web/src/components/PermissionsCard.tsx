import { useEffect, useMemo, useRef, useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { t, tMap, useLang } from '../i18n/index.ts';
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
  /** Подписи встроенных категорий на языке панели (ключ — сама категория). */
  categoryLabels?: Record<string, string>;
  entries: PermEntry[];
  learned: string[];
  suggestAfter: number;
  /** «Разрешать всегда» из чата: части команд Bash и инструменты целиком (держит менеджер сессий). */
  chatRules?: { bash: string[]; tools: string[] };
  stored: boolean;
}

const RISK_LABEL = tMap<Risk>({
  read: 'settings.perm.risk.read',
  write: 'settings.perm.risk.write',
  delete: 'settings.perm.risk.delete',
  publish: 'settings.perm.risk.publish',
  network: 'settings.perm.risk.network',
  danger: 'settings.perm.risk.danger',
});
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
      aria-label={t('settings.perm.wholeCategory')}
      checked={all}
      disabled={busy || bulkable.length === 0}
      onClick={(e) => e.stopPropagation()}
      onChange={() => onToggle(!all)}
    />
  );
}

export function PermissionsCard({ projectId }: { projectId: string }) {
  useLang();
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
        <div className="card-title">{t('settings.perm.title')}</div>
        {error ? <div className="banner error">{error}</div> : <p className="muted small">{t('common.loading')}</p>}
      </section>
    );
  }

  const toggle = (e: PermEntry) => {
    const on = e.state !== 'on';
    if (on && e.risk === 'publish' && v.git === 'ask' && !confirm(t('settings.perm.confirmPublish', { pattern: e.pattern }))) return;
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
    if (!confirm(t('settings.perm.confirmDelete', { pattern: e.pattern }))) return;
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
      <div className="card-title">{t('settings.perm.title')}</div>
      <p className="muted small">
        {t('settings.perm.hint', { ask: v.git === 'ask' ? t('settings.perm.hintAsk') : '' })}
      </p>
      {!v.stored && <div className="banner">{t('settings.perm.oldConfig')}</div>}
      <div className="perms-bar">
        <input
          type="search"
          placeholder={t('settings.perm.search')}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <button
          type="button"
          className="btn small"
          disabled={busy}
          onClick={() => void bulk({ on: true, safe: true })}
          title={t('settings.perm.safeTitle')}
        >
          {t('settings.perm.allowSafe')}
        </button>
        <button
          type="button"
          className="btn ghost small"
          disabled={busy}
          onClick={() => void bulk({ on: false })}
        >
          {t('settings.perm.clearAll')}
        </button>
        <label className="settings-toggle small">
          <input
            type="checkbox"
            checked={showHidden}
            onChange={(e) => setShowHidden(e.target.checked)}
          />
          <span>{t('settings.perm.hidden')}</span>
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
              <span className="perms-cat-name">{v.categoryLabels?.[g.category] ?? g.category}</span>
              <span className="muted small">
                {t('settings.perm.xOfY', { x: on, y: g.entries.length })}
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
                      <> · {e.source === 'custom' ? t('settings.perm.own') : t('settings.perm.source', { source: e.source })}</>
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
                          {t('common.edit')}
                        </button>
                        <button
                          type="button"
                          className="btn ghost small"
                          disabled={busy}
                          onClick={() => removeCustom(e)}
                        >
                          {t('common.delete')}
                        </button>
                      </>
                    ) : (
                      <button
                        type="button"
                        className="btn ghost small"
                        disabled={busy}
                        onClick={() => void hide(e, !e.hidden)}
                      >
                        {e.hidden ? t('settings.perm.show') : t('settings.perm.hide')}
                      </button>
                    )}
                  </div>
                </li>
              ))}
            </ul>
          </details>
        );
      })}
      {groups.length === 0 && <p className="muted small">{t('settings.nav.nothing')}</p>}

      <div className="perms-sub">{editing ? t('settings.perm.editOwn') : t('settings.perm.addOwn')}</div>
      <p className="muted small">{t('settings.perm.syntax')}</p>
      <div className="perms-form">
        <input
          placeholder="Bash(just build:*)"
          value={draft.pattern}
          onChange={(e) => setDraft({ ...draft, pattern: e.target.value })}
        />
        <input
          list="perm-cats"
          placeholder={t('settings.perm.category')}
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
          placeholder={t('settings.perm.description')}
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
            <span>{t('settings.perm.enableHere')}</span>
          </label>
        )}
        <button
          type="button"
          className="btn small primary"
          disabled={busy || !draft.pattern.trim()}
          onClick={() => void addCustom()}
        >
          {editing ? t('common.save') : t('common.add')}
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
            {t('common.cancel')}
          </button>
        )}
      </div>

      <div className="perms-sub">{t('settings.perm.learned')}</div>
      <p className="muted small">
        {t('settings.perm.learnedHint')}
      </p>
      {v.learned.length === 0 && <p className="muted small">{t('settings.perm.none')}</p>}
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
                {t('settings.perm.toLibrary')}
              </button>
              <button
                type="button"
                className="btn ghost small"
                disabled={busy}
                onClick={() => void run(() => api<PermView>(url, { method: 'PUT', json: { learned: v.learned.filter((x) => x !== p) } }))}
              >
                {t('settings.perm.remove')}
              </button>
            </div>
          </li>
        ))}
      </ul>
      <label className="field">
        <span>{t('settings.perm.suggestAfter')}</span>
        <input
          type="number"
          min={0}
          max={100}
          value={v.suggestAfter}
          onChange={(e) => void run(() => api<PermView>(url, { method: 'PUT', json: { suggestAfter: Math.max(0, Number(e.target.value) || 0) } }))}
        />
        <small className="muted">{t('settings.perm.suggestZero')}</small>
      </label>

      <div className="perms-sub">{t('settings.perm.fromChat')}</div>
      <p className="muted small">{t('settings.perm.fromChatHint')}</p>
      {(v.chatRules?.bash.length ?? 0) + (v.chatRules?.tools.length ?? 0) === 0 && <p className="muted small">{t('settings.perm.none')}</p>}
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
                {t('settings.perm.remove')}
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
  useLang();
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
      setNote(t('settings.warm.saved'));
    } catch (e) {
      setNote(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <div className="card-title">{t('settings.warm.title')}</div>
      <p className="muted small">
        {t('settings.warm.hint')}
      </p>
      <WarmStatusLine projectId={project.id} />
      <label className="field">
        <span>{t('settings.warm.warmup')}</span>
        <select
          value={d.warm}
          onChange={(e) => setD({ ...d, warm: e.target.value })}
        >
          <option value="auto">{t('settings.warm.auto')}</option>
          <option value="off">{t('settings.warm.off')}</option>
        </select>
      </label>
      <label className="field wide">
        <span>{t('settings.warm.commands')}</span>
        <textarea
          rows={3}
          placeholder="yarn install --offline --frozen-lockfile"
          value={d.commands}
          onChange={(e) => setD({ ...d, commands: e.target.value })}
        />
        <small className="muted">{t('settings.warm.commandsHint')}</small>
      </label>
      <label className="field wide">
        <span>{t('settings.warm.setup')}</span>
        <textarea
          rows={4}
          placeholder={'{ "copy": [".env"], "install": [{ "lock": "bun.lock", "run": "bun install --frozen-lockfile" }], "repos": { "server": { "copy": ["config/config.yml"] } } }'}
          value={d.setup}
          onChange={(e) => setD({ ...d, setup: e.target.value })}
        />
        <small className="muted">
          {t('settings.warm.setupHint')}
        </small>
      </label>
      <div className="settings-inline">
        <label className="field">
          <span>{t('settings.warm.timeout')}</span>
          <input
            type="number"
            min={10}
            placeholder="600"
            value={d.timeout}
            onChange={(e) => setD({ ...d, timeout: e.target.value })}
          />
        </label>
        <label className="field">
          <span>{t('settings.warm.cap')}</span>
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
          {t('common.save')}
        </button>
        {note && <span className="small muted">{note}</span>}
      </div>
    </section>
  );
}
