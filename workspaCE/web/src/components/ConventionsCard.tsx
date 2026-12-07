import { useEffect, useState } from "react";
import type { ProjectSettings, SettingsInfo } from "../../../shared/types.ts";
import { api, errorText, useApi } from "../api.ts";
import { Field } from "./SettingsView.tsx";
import "./SkillsSettings.css";

/**
 * Правила репозиториев для коммитов, веток и PR/MR (`board/conventions/`, `board/rules_review.rs`):
 * найденное в файлах репозитория, решения куратора и правки владельца — по каждому репозиторию.
 */

interface Eff {
  value: unknown;
  origin: string;
  source: string;
}

interface RepoRules {
  name: string;
  path: string;
  files: string[];
  effective: Record<string, Eff>;
  any: boolean;
  gate: boolean;
  gateSet: boolean;
  owner: Record<string, unknown> | null;
  reviewedAt: string | null;
  reviewedBy: string | null;
  pending: boolean;
}

interface Info {
  repos: RepoRules[];
  fields: string[];
  project: Record<string, unknown> | null;
  gate: boolean | null;
  reviewModel: string | null;
}

const LABEL: Record<string, string> = {
  commitStyle: "Стиль коммитов",
  commitPattern: "Формат первой строки (regex)",
  commitExample: "Пример коммита",
  commitTypes: "Типы (conventional)",
  language: "Язык",
  subjectMax: "Длина первой строки",
  trailers: "Обязательные строки в конце",
  mergeTemplate: "Слияние панели",
  syncTemplate: "Слияние базы в ветку",
  branchTemplate: "Имя ветки",
  branchPattern: "Формат ветки (regex)",
  prTitleTemplate: "Заголовок PR/MR",
  prBodyTemplate: "Текст PR/MR",
  notes: "Правила агенту",
};
const LISTS = new Set(["commitTypes", "trailers", "notes"]);
const ORIGIN_CLASS: Record<string, string> = {
  владелец: "ok",
  куратор: "ok",
};

const show = (v: unknown): string =>
  Array.isArray(v)
    ? v.join(", ")
    : typeof v === "string" || typeof v === "number"
      ? String(v)
      : "";

type Draft = Record<string, string>;

const draftOf = (o: Record<string, unknown> | null | undefined): Draft => {
  const d: Draft = {};
  for (const [k, v] of Object.entries(o ?? {})) {
    if (k === "off" || k === "gate") d[k] = String(v);
    else if (Array.isArray(v)) d[k] = v.join(k === "notes" ? "\n" : ", ");
    else if (v !== null && v !== undefined) d[k] = String(v);
  }
  return d;
};

function fromDraft(d: Draft): Record<string, unknown> | null {
  const out: Record<string, unknown> = {};
  for (const [k, raw] of Object.entries(d)) {
    const v = raw.trim();
    if (!v) continue;
    if (k === "off") {
      if (v === "true") out.off = true;
    } else if (k === "gate") {
      if (v === "true" || v === "false") out.gate = v === "true";
    } else if (k === "subjectMax") {
      const n = Number(v);
      if (Number.isFinite(n) && n > 0) out[k] = Math.round(n);
    } else if (LISTS.has(k)) {
      out[k] = v
        .split(k === "notes" ? "\n" : /[,\n]/)
        .map((s) => s.trim())
        .filter(Boolean);
    } else out[k] = v;
  }
  return Object.keys(out).length > 0 ? out : null;
}

const when = (iso: string | null) => {
  if (!iso) return "";
  const d = new Date(iso);
  return Number.isNaN(d.getTime())
    ? iso
    : d.toLocaleString("ru-RU", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
};

function FieldInputs({
  fields,
  draft,
  placeholder,
  set,
}: {
  fields: string[];
  draft: Draft;
  placeholder: (k: string) => string;
  set: (k: string, v: string) => void;
}) {
  return (
    <div className="settings-grid cv-edit">
      {fields.map((k) =>
        k === "notes" || k === "prBodyTemplate" ? (
          <Field key={k} label={LABEL[k] ?? k} wide>
            <textarea
              rows={3}
              value={draft[k] ?? ""}
              placeholder={placeholder(k)}
              onChange={(e) => set(k, e.target.value)}
            />
          </Field>
        ) : (
          <Field key={k} label={LABEL[k] ?? k}>
            <input
              value={draft[k] ?? ""}
              placeholder={placeholder(k)}
              onChange={(e) => set(k, e.target.value)}
            />
          </Field>
        ),
      )}
    </div>
  );
}

export function ConventionsCard({
  project,
  onSaved,
}: {
  project: ProjectSettings;
  onSaved: (i: SettingsInfo) => void;
}) {
  const [tick, setTick] = useState(0);
  const [rescan, setRescan] = useState(false);
  const base = `/api/p/${encodeURIComponent(project.id)}/board/conventions`;
  const info = useApi<Info>(rescan ? `${base}?rescan=1` : base, tick);
  const data = info.data;
  const [gate, setGate] = useState("");
  const [model, setModel] = useState("");
  const [proj, setProj] = useState<Draft>({});
  const [repos, setRepos] = useState<Record<string, Draft>>({});
  const [open, setOpen] = useState<string | null>(null);
  const [state, setState] = useState<{ busy?: boolean; error?: string; saved?: boolean }>({});
  const init = () => {
    if (!data) return;
    setGate(data.gate === null || data.gate === undefined ? "" : String(data.gate));
    setModel(data.reviewModel ?? "");
    setProj(draftOf(data.project));
    setRepos(Object.fromEntries(data.repos.map((r) => [r.name, draftOf(r.owner)])));
  };
  useEffect(init, [data]); // eslint-disable-line react-hooks/exhaustive-deps
  const out = () => {
    const rs: Record<string, unknown> = {};
    for (const [n, d] of Object.entries(repos)) {
      const v = fromDraft(d);
      if (v) rs[n] = v;
    }
    const conv: Record<string, unknown> = {};
    if (gate) conv.gate = gate === "true";
    const p = fromDraft(proj);
    if (p) conv.project = p;
    if (Object.keys(rs).length > 0) conv.repos = rs;
    return { conv: Object.keys(conv).length > 0 ? conv : null, model: model.trim() };
  };
  const dirty =
    !!data &&
    (gate !== (data.gate === null || data.gate === undefined ? "" : String(data.gate)) ||
      model !== (data.reviewModel ?? "") ||
      JSON.stringify(fromDraft(proj)) !== JSON.stringify(fromDraft(draftOf(data.project))) ||
      data.repos.some(
        (r) => JSON.stringify(fromDraft(repos[r.name] ?? {})) !== JSON.stringify(fromDraft(draftOf(r.owner))),
      ));
  const save = async () => {
    setState({ busy: true });
    try {
      const o = out();
      onSaved(
        await api<SettingsInfo>(`/api/settings/projects/${project.id}`, {
          method: "PUT",
          json: { conventions: o.conv, rulesReview: o.model ? { model: o.model } : null },
        }),
      );
      setState({ saved: true });
      setTick((t) => t + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const reviewAgain = async (repo: string) => {
    setState({ busy: true });
    try {
      await api(`${base}/review/${encodeURIComponent(repo)}`, { method: "POST" });
      setState({});
      setTick((t) => t + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const withRules = data?.repos.filter((r) => r.any).length ?? 0;
  const fields = data?.fields ?? [];
  return (
    <section className="card">
      <div className="card-title">
        Правила проекта (коммиты, ветки, PR){" "}
        <span className={`chip tiny${withRules > 0 ? " ok" : ""}`}>
          {!data
            ? "не подключено"
            : withRules > 0
              ? `${withRules} из ${data.repos.length} репоз.`
              : "не подключено"}
        </span>
      </div>
      <p className="muted small">
        У каждого репозитория свои правила: панель находит их в CLAUDE.md,
        AGENTS.md, скиллах, .cursor/rules, commitlint, хуках и шаблонах PR,
        куратор перечитывает их при изменениях. По ним панель называет ветку
        задачи, пишет свои слияния и PR/MR, напоминает агенту на Running и
        Review (любой модели) и проверяет коммиты перед слиянием. Правка
        владельца главнее куратора и найденного.
      </p>
      {info.error && !data && <p className="muted small">не подключено: {info.error}</p>}
      {data && (
        <>
          <div className="settings-grid">
            <Field label="Ворота «коммиты по правилам»" hint="авто — включены, где правила есть">
              <select
                value={gate}
                onChange={(e) => {
                  setState({});
                  setGate(e.target.value);
                }}
              >
                <option value="">авто</option>
                <option value="true">вкл</option>
                <option value="false">выкл</option>
              </select>
            </Field>
            <Field label="Модель для чтения правил" hint="пусто — читает сам куратор">
              <input
                value={model}
                placeholder="куратор"
                onChange={(e) => {
                  setState({});
                  setModel(e.target.value);
                }}
              />
            </Field>
          </div>
          <ul className="sk-list">
            {data.repos.map((r) => {
              const d = repos[r.name] ?? {};
              const isOpen = open === r.name;
              const rows = fields.filter((k) => r.effective[k]);
              return (
                <li key={r.name} className={`sk-item${r.any ? "" : " sk-off"}`}>
                  <div className="sk-head">
                    <b className="sk-name">{r.name}</b>
                    <span className={`chip tiny${r.any ? " ok" : ""}`}>
                      {r.any ? (r.gate ? "правила · ворота вкл" : "правила") : "правил нет"}
                    </span>
                    <span className="small muted">
                      {r.reviewedAt
                        ? `проверено: ${r.reviewedBy ?? "куратор"}, ${when(r.reviewedAt)}`
                        : r.pending
                          ? "ждёт куратора"
                          : "куратор ещё не смотрел"}
                    </span>
                    <button
                      type="button"
                      className="btn small ghost"
                      disabled={state.busy}
                      onClick={() => void reviewAgain(r.name)}
                    >
                      Проверить заново
                    </button>
                    <button
                      type="button"
                      className="btn small ghost"
                      onClick={() => setOpen(isOpen ? null : r.name)}
                    >
                      {isOpen ? "свернуть" : "править"}
                    </button>
                  </div>
                  {rows.length === 0 ? (
                    <div className="small muted sk-desc">
                      Правил не найдено — панель ведёт себя как раньше.
                      {r.files.length > 0 ? ` Просмотрено: ${r.files.join(", ")}.` : ""}
                    </div>
                  ) : (
                    <dl className="cv-rules small">
                      {rows.map((k) => {
                        const e = r.effective[k];
                        return (
                          <div key={k} className="cv-row">
                            <dt className="muted">{LABEL[k] ?? k}</dt>
                            <dd>
                              <code>{show(e.value)}</code>{" "}
                              <span className={`chip tiny ${ORIGIN_CLASS[e.origin] ?? ""}`}>{e.origin}</span>{" "}
                              <span className="muted">{e.source}</span>
                            </dd>
                          </div>
                        );
                      })}
                    </dl>
                  )}
                  {isOpen && (
                    <>
                      <div className="settings-grid">
                        <Field label="Ворота у репозитория">
                          <select
                            value={d.gate ?? ""}
                            onChange={(e) => setRepos((x) => ({ ...x, [r.name]: { ...d, gate: e.target.value } }))}
                          >
                            <option value="">как у проекта</option>
                            <option value="true">вкл</option>
                            <option value="false">выкл</option>
                          </select>
                        </Field>
                        <label className="small sk-flag">
                          <input
                            type="checkbox"
                            checked={d.off === "true"}
                            onChange={(e) =>
                              setRepos((x) => ({ ...x, [r.name]: { ...d, off: e.target.checked ? "true" : "" } }))
                            }
                          />{" "}
                          не брать найденное и решения куратора
                        </label>
                      </div>
                      <FieldInputs
                        fields={fields}
                        draft={d}
                        placeholder={(k) => show(r.effective[k]?.value)}
                        set={(k, v) => {
                          setState({});
                          setRepos((x) => ({ ...x, [r.name]: { ...d, [k]: v } }));
                        }}
                      />
                    </>
                  )}
                </li>
              );
            })}
          </ul>
          <details className="small">
            <summary>Общие умолчания проекта (репозиторий берёт их, если своих нет)</summary>
            <FieldInputs
              fields={fields}
              draft={proj}
              placeholder={() => ""}
              set={(k, v) => {
                setState({});
                setProj((p) => ({ ...p, [k]: v }));
              }}
            />
          </details>
          <p className="small muted">
            Подстановки в шаблонах: {"{task.title} {task.id} {task.number} {redmine} {type} {slug} {base}"}.
          </p>
          <div className="settings-inline">
            <button type="button" className="btn primary small" disabled={!dirty || state.busy} onClick={() => void save()}>
              {state.busy ? "Сохраняю…" : "Сохранить правила"}
            </button>
            <button
              type="button"
              className="btn small ghost"
              onClick={() => {
                setRescan(true);
                setTick((t) => t + 1);
              }}
            >
              Пересканировать
            </button>
            {state.saved && !dirty && <span className="small muted">Сохранено · действует сразу</span>}
          </div>
          {state.error && <div className="banner error">{state.error}</div>}
        </>
      )}
    </section>
  );
}
