import { useEffect, useState } from "react";
import type { ProjectSettings, SettingsInfo } from "../../../shared/types.ts";
import { api, errorText, useApi } from "../api.ts";
import { dateFormat, t, tMap } from "../i18n/index.ts";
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

const LABEL: Record<string, string> = tMap({
  commitStyle: "settings.conv.label.commitStyle",
  commitPattern: "settings.conv.label.commitPattern",
  commitExample: "settings.conv.label.commitExample",
  commitTypes: "settings.conv.label.commitTypes",
  language: "settings.conv.label.language",
  subjectMax: "settings.conv.label.subjectMax",
  trailers: "settings.conv.label.trailers",
  mergeTemplate: "settings.conv.label.mergeTemplate",
  syncTemplate: "settings.conv.label.syncTemplate",
  branchTemplate: "settings.conv.label.branchTemplate",
  branchPattern: "settings.conv.label.branchPattern",
  prTitleTemplate: "settings.conv.label.prTitleTemplate",
  prBodyTemplate: "settings.conv.label.prBodyTemplate",
  notes: "settings.conv.label.notes",
});
const LISTS = new Set(["commitTypes", "trailers", "notes"]);
// Источник приходит с сервера по-русски.
const ORIGIN_CLASS: Record<string, string> = {
  владелец: "ok", // i18n-ok: server origin value
  куратор: "ok", // i18n-ok: server origin value
};
const originText = (o: string): string =>
  o === "владелец" ? t("settings.conv.originOwner") : o === "куратор" ? t("settings.conv.originCurator") : o; // i18n-ok: server origin value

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
    : dateFormat({ day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }).format(d);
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
      setTick((n) => n + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const reviewAgain = async (repo: string) => {
    setState({ busy: true });
    try {
      await api(`${base}/review/${encodeURIComponent(repo)}`, { method: "POST" });
      setState({});
      setTick((n) => n + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  const withRules = data?.repos.filter((r) => r.any).length ?? 0;
  const fields = data?.fields ?? [];
  return (
    <section className="card">
      <div className="card-title">
        {t("settings.conv.title")}{" "}
        <span className={`chip tiny${withRules > 0 ? " ok" : ""}`}>
          {!data
            ? t("settings.conv.notConnected")
            : withRules > 0
              ? t("settings.conv.withRules", { n: withRules, total: data.repos.length })
              : t("settings.conv.notConnected")}
        </span>
      </div>
      <p className="muted small">
        {t("settings.conv.hint")}
      </p>
      {info.error && !data && <p className="muted small">{t("settings.conv.notConnected")}: {info.error}</p>}
      {data && (
        <>
          <div className="settings-grid">
            <Field label={t("settings.conv.gate")} hint={t("settings.conv.gateHint")}>
              <select
                value={gate}
                onChange={(e) => {
                  setState({});
                  setGate(e.target.value);
                }}
              >
                <option value="">{t("settings.conv.auto")}</option>
                <option value="true">{t("settings.conv.on")}</option>
                <option value="false">{t("settings.conv.off")}</option>
              </select>
            </Field>
            <Field label={t("settings.conv.model")} hint={t("settings.conv.modelHint")}>
              <input
                value={model}
                placeholder={t("settings.conv.curator")}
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
                      {r.any ? (r.gate ? t("settings.conv.rulesGate") : t("settings.conv.rules")) : t("settings.conv.noRules")}
                    </span>
                    <span className="small muted">
                      {r.reviewedAt
                        ? t("settings.conv.reviewed", { by: r.reviewedBy ?? t("settings.conv.curator"), when: when(r.reviewedAt) })
                        : r.pending
                          ? t("settings.conv.pending")
                          : t("settings.conv.notReviewed")}
                    </span>
                    <button
                      type="button"
                      className="btn small ghost"
                      disabled={state.busy}
                      onClick={() => void reviewAgain(r.name)}
                    >
                      {t("settings.conv.reviewAgain")}
                    </button>
                    <button
                      type="button"
                      className="btn small ghost"
                      onClick={() => setOpen(isOpen ? null : r.name)}
                    >
                      {isOpen ? t("settings.conv.collapse") : t("settings.conv.edit")}
                    </button>
                  </div>
                  {rows.length === 0 ? (
                    <div className="small muted sk-desc">
                      {t("settings.conv.noneFound")}
                      {r.files.length > 0 ? ` ${t("settings.conv.scanned", { files: r.files.join(", ") })}` : ""}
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
                              <span className={`chip tiny ${ORIGIN_CLASS[e.origin] ?? ""}`}>{originText(e.origin)}</span>{" "}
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
                        <Field label={t("settings.conv.repoGate")}>
                          <select
                            value={d.gate ?? ""}
                            onChange={(e) => setRepos((x) => ({ ...x, [r.name]: { ...d, gate: e.target.value } }))}
                          >
                            <option value="">{t("settings.conv.likeProject")}</option>
                            <option value="true">{t("settings.conv.on")}</option>
                            <option value="false">{t("settings.conv.off")}</option>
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
                          {t("settings.conv.off2")}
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
            <summary>{t("settings.conv.defaults")}</summary>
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
            {t("settings.conv.substitutions")} {"{task.title} {task.id} {task.number} {redmine} {type} {slug} {base}"}.
          </p>
          <div className="settings-inline">
            <button type="button" className="btn primary small" disabled={!dirty || state.busy} onClick={() => void save()}>
              {state.busy ? t("common.saving") : t("settings.conv.save")}
            </button>
            <button
              type="button"
              className="btn small ghost"
              onClick={() => {
                setRescan(true);
                setTick((n) => n + 1);
              }}
            >
              {t("settings.conv.rescan")}
            </button>
            {state.saved && !dirty && <span className="small muted">{t("settings.app.saved")}</span>}
          </div>
          {state.error && <div className="banner error">{state.error}</div>}
        </>
      )}
    </section>
  );
}
