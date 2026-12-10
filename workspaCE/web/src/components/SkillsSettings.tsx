import { useEffect, useState } from "react";
import type { ProjectSettings, SettingsInfo } from "../../../shared/types.ts";
import { api, errorText, useApi } from "../api.ts";
import { fmtNumber, t, tMap } from "../i18n/index.ts";
import { Field } from "./SettingsView.tsx";
import "./BoardMetrics.css";
import "./SkillsSettings.css";

/**
 * Скиллы для разных моделей (`board/skill_inject.rs`, `board/skill_usage.rs`): флаг «важный» —
 * панель сама вставляет сжатый чек-лист скилла в сообщение фазы (не в системный промпт), режим
 * `injectEssentialSkills` и вызовы скиллов по моделям.
 */

interface Trigger {
  phases: string[];
  keywords: string[];
  bugOnly: boolean;
}

interface SkillConf {
  essential: boolean;
  essentialDefault: boolean;
  checklist: string;
  checklistDefault: string;
  checklistCustom: boolean;
  trigger: Trigger;
  triggerDefault: Trigger;
  triggerCustom: boolean;
  when?: string;
  origin?: string;
  rulesSkill?: boolean;
}

interface SkillRow {
  name: string;
  description: string;
  source: "repo" | "harness";
  path: string;
  repo?: string;
  conf: SkillConf;
  usage: Record<string, number>;
}

interface SkillsInfo {
  mode: Mode;
  modeSet: boolean;
  skills: SkillRow[];
  phases: string[];
}

type Mode = "all" | "nonClaude" | "off";

const MODE: Record<Mode, string> = tMap({
  nonClaude: "integrations.skills.modeNonClaude",
  all: "integrations.skills.modeAll",
  off: "integrations.skills.modeOff",
});
/** Значение `origin`, которое присылает сервер для настроек по умолчанию. */
const ORIGIN_DEFAULT = "по умолчанию"; // i18n-ok: value sent by the server
const PHASE: Record<string, string> = {
  planning: "Planning",
  running: "Running",
  review: "Review",
};

const obj = (v: unknown): Record<string, Record<string, unknown>> =>
  typeof v === "object" && v !== null
    ? (v as Record<string, Record<string, unknown>>)
    : {};

interface Draft {
  essential: boolean;
  checklist: string;
  phases: string[];
  keywords: string;
  bugOnly: boolean;
}

const draftOf = (c: SkillConf): Draft => ({
  essential: c.essential,
  checklist: c.checklist,
  phases: c.trigger.phases,
  keywords: c.trigger.keywords.join(", "),
  bugOnly: c.trigger.bugOnly,
});

function triggerText(tr: Trigger): string {
  if (tr.phases.length === 0) return t("integrations.skills.triggerNone");
  const ph = tr.phases.map((p) => PHASE[p] ?? p).join(", ");
  const kw = tr.keywords.length > 0 ? t("integrations.skills.triggerWords", { words: tr.keywords.join(", ") }) : "";
  return `${ph}${tr.bugOnly ? t("integrations.skills.triggerBugs") : ""}${kw}`;
}

export function SkillsSettingsCard({
  project,
  onSaved,
}: {
  project: ProjectSettings;
  onSaved: (i: SettingsInfo) => void;
}) {
  const [tick, setTick] = useState(0);
  const info = useApi<SkillsInfo>(
    `/api/p/${encodeURIComponent(project.id)}/board/skills`,
    tick,
  );
  const p = project as unknown as Record<string, unknown>;
  const [mode, setMode] = useState<Mode>("nonClaude");
  const [drafts, setDrafts] = useState<Record<string, Draft>>({});
  const [open, setOpen] = useState<string | null>(null);
  const [state, setState] = useState<{
    busy?: boolean;
    error?: string;
    saved?: boolean;
  }>({});
  const data = info.data;
  const init = () => {
    if (!data) return;
    setMode(data.mode);
    setDrafts(
      Object.fromEntries(data.skills.map((s) => [s.name, draftOf(s.conf)])),
    );
  };
  useEffect(init, [data]); // eslint-disable-line react-hooks/exhaustive-deps
  const dirty =
    !!data &&
    (mode !== data.mode ||
      data.skills.some(
        (s) =>
          JSON.stringify(drafts[s.name]) !== JSON.stringify(draftOf(s.conf)),
      ));
  const set = (name: string, patch: Partial<Draft>) => {
    setState({});
    setDrafts((d) => ({ ...d, [name]: { ...d[name], ...patch } }));
  };
  const save = async () => {
    if (!data) return;
    setState({ busy: true });
    try {
      // Пишутся только отличия от умолчаний; чужие записи `skillSettings` (скиллы, которых сейчас нет) остаются.
      const prev = obj(p.skillSettings);
      const out: Record<string, Record<string, unknown>> = { ...prev };
      for (const s of data.skills) {
        const d = drafts[s.name];
        if (!d) continue;
        const e: Record<string, unknown> = {};
        if (d.essential !== s.conf.essentialDefault) e.essential = d.essential;
        if (
          d.checklist.trim() &&
          d.checklist.trim() !== s.conf.checklistDefault.trim()
        )
          e.checklist = d.checklist.trim();
        const kw = d.keywords
          .split(",")
          .map((k) => k.trim())
          .filter(Boolean);
        const trig: Trigger = {
          phases: d.phases,
          keywords: kw,
          bugOnly: d.bugOnly,
        };
        if (JSON.stringify(trig) !== JSON.stringify(s.conf.triggerDefault)) {
          e.phases = trig.phases;
          e.keywords = trig.keywords;
          e.bugOnly = trig.bugOnly;
        }
        if (Object.keys(e).length > 0) out[s.name] = e;
        else delete out[s.name];
      }
      const body: Record<string, unknown> = {
        skillSettings: Object.keys(out).length > 0 ? out : null,
      };
      body.injectEssentialSkills = mode === "nonClaude" ? null : mode;
      onSaved(
        await api<SettingsInfo>(`/api/settings/projects/${project.id}`, {
          method: "PUT",
          json: body,
        }),
      );
      setState({ saved: true });
      setTick((n) => n + 1);
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };
  return (
    <section className="card">
      <div className="card-title">
        {t("integrations.skills.title")}{" "}
        <span
          className={`chip tiny${data && mode !== "off" && data.skills.some((s) => drafts[s.name]?.essential) ? " ok" : ""}`}
        >
          {!data ? t("integrations.accounts.notConnected") : mode === "off" ? t("integrations.skills.modeOff") : MODE[mode]}
        </span>
      </div>
      <p className="muted small">
        {t("integrations.skills.intro")}
      </p>
      {info.error && !data && (
        <p className="muted small">{t("integrations.tokens.notConnected", { error: info.error })}</p>
      )}
      {data && (
        <>
          <div className="settings-grid">
            <Field
              label={t("integrations.skills.insertLabel")}
              hint={t("integrations.skills.insertHint")}
            >
              <select
                value={mode}
                onChange={(e) => {
                  setState({});
                  setMode(e.target.value as Mode);
                }}
              >
                {(["nonClaude", "all", "off"] as Mode[]).map((m) => (
                  <option key={m} value={m}>
                    {MODE[m]}
                  </option>
                ))}
              </select>
            </Field>
          </div>
          {data.skills.length === 0 && (
            <p className="small muted">
              {t("integrations.skills.none")}
            </p>
          )}
          <ul className="sk-list">
            {data.skills.map((s) => {
              const d = drafts[s.name] ?? draftOf(s.conf);
              const usage = Object.entries(s.usage).sort((a, b) => b[1] - a[1]);
              const isOpen = open === s.name;
              return (
                <li
                  key={`${s.name}@${s.repo ?? ""}`}
                  className={`sk-item${d.essential ? "" : " sk-off"}`}
                >
                  <div className="sk-head">
                    <label className="small sk-flag">
                      <input
                        type="checkbox"
                        checked={d.essential}
                        onChange={(e) =>
                          set(s.name, { essential: e.target.checked })
                        }
                      />{" "}
                      {t("integrations.skills.essential")}
                    </label>
                    <b className="sk-name">{s.name}</b>
                    <span className="chip tiny">
                      {s.source === "harness" ? t("integrations.skills.harness") : s.repo ?? t("integrations.skills.repository")}
                    </span>
                    {s.conf.origin && s.conf.origin !== ORIGIN_DEFAULT && (
                      <span className="chip tiny">{s.conf.origin}</span>
                    )}
                    {s.conf.rulesSkill && (
                      <span className="chip tiny" title={t("integrations.skills.rulesTitle")}>
                        {t("integrations.skills.rules")}
                      </span>
                    )}
                    <button
                      type="button"
                      className="btn small ghost"
                      onClick={() => setOpen(isOpen ? null : s.name)}
                    >
                      {isOpen ? t("integrations.skills.collapse") : t("integrations.skills.checklistAndTrigger")}
                    </button>
                  </div>
                  <div className="small muted sk-desc">
                    {s.description || t("integrations.mcpDialog.noDescription")}
                  </div>
                  {s.conf.when && (
                    <div className="small sk-desc">{t("integrations.skills.when", { when: s.conf.when })}</div>
                  )}
                  <div className="small sk-meta">
                    <span className={d.phases.length === 0 ? "muted" : ""}>
                      {t("integrations.skills.trigger")}{" "}
                      {triggerText({
                        phases: d.phases,
                        keywords: d.keywords
                          .split(",")
                          .map((k) => k.trim())
                          .filter(Boolean),
                        bugOnly: d.bugOnly,
                      })}
                    </span>
                    <span className={usage.length === 0 ? "muted" : ""}>
                      {" "}
                      · {t("integrations.skills.calls30")}{" "}
                      {usage.length === 0
                        ? t("common.none").toLowerCase()
                        : usage.map(([m, n]) => `${m} ${n}`).join(", ")}
                    </span>
                  </div>
                  {isOpen && (
                    <div className="sk-edit">
                      <Field
                        label={t("integrations.skills.checklist")}
                        hint={
                          s.conf.checklistCustom ||
                          d.checklist !== s.conf.checklistDefault
                            ? t("integrations.skills.checklistCustom")
                            : t("integrations.skills.checklistBuilt")
                        }
                        wide
                      >
                        <textarea
                          rows={Math.min(
                            10,
                            Math.max(3, d.checklist.split("\n").length + 1),
                          )}
                          value={d.checklist}
                          onChange={(e) =>
                            set(s.name, { checklist: e.target.value })
                          }
                        />
                      </Field>
                      {d.checklist !== s.conf.checklistDefault && (
                        <button
                          type="button"
                          className="btn small ghost"
                          onClick={() =>
                            set(s.name, { checklist: s.conf.checklistDefault })
                          }
                        >
                          {t("integrations.skills.restore")}
                        </button>
                      )}
                      <div className="settings-inline">
                        <span className="small">{t("integrations.skills.phases")}</span>
                        {data.phases.map((ph) => (
                          <label key={ph} className="small">
                            <input
                              type="checkbox"
                              checked={d.phases.includes(ph)}
                              onChange={(e) =>
                                set(s.name, {
                                  phases: e.target.checked
                                    ? [...new Set([...d.phases, ph])]
                                    : d.phases.filter((x) => x !== ph),
                                })
                              }
                            />{" "}
                            {PHASE[ph] ?? ph}
                          </label>
                        ))}
                        <label className="small">
                          <input
                            type="checkbox"
                            checked={d.bugOnly}
                            onChange={(e) =>
                              set(s.name, { bugOnly: e.target.checked })
                            }
                          />{" "}
                          {t("integrations.skills.bugsOnly")}
                        </label>
                      </div>
                      <Field
                        label={t("integrations.skills.keywords")}
                        hint={t("integrations.skills.keywordsHint")}
                        wide
                      >
                        <input
                          value={d.keywords}
                          onChange={(e) =>
                            set(s.name, { keywords: e.target.value })
                          }
                        />
                      </Field>
                      <div className="small muted">{s.path}</div>
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        </>
      )}
      <div className="settings-inline">
        <button
          type="button"
          className="btn small"
          disabled={state.busy || !dirty}
          onClick={() => void save()}
        >
          {state.busy ? t("common.saving") : t("common.save")}
        </button>
        {dirty && (
          <button type="button" className="btn small ghost" onClick={init}>
            {t("common.cancel")}
          </button>
        )}
        {state.saved && !dirty && (
          <span className="small muted">{t("integrations.tokens.savedNow")}</span>
        )}
        {state.error && <span className="small error-text">{state.error}</span>}
      </div>
    </section>
  );
}

// ---------- «Статистика» ----------

interface UseStats {
  sessions: number;
  responses: number;
  skillCalls: number;
  ownerCalls: number;
  sessionsWithSkill: number;
  callsPerTask: number;
  top: Record<string, number>;
  verifyExpected: number;
  verifyMissed: number;
  bugTasks: number;
  bugMissed: number;
  keywordExpected: number;
  keywordMissed: number;
  missed: number;
  claude: boolean;
}

interface UsageInfo {
  total: UseStats;
  models: (UseStats & { model: string })[];
  providers: (UseStats & { provider: string })[];
  skills: number;
  essential: string[];
  mode: Mode;
}

const top3 = (top: Record<string, number>) =>
  Object.entries(top)
    .sort((a, b) => b[1] - a[1])
    .slice(0, 3)
    .map(([k, v]) => `${k} ${v}`)
    .join(", ") || "—";

const frac = (miss: number, all: number) =>
  all === 0 ? "—" : t("integrations.skills.frac", { miss, all });

/** Вызовы скиллов по моделям за срок «Статистики». */
export function SkillUsageSection({
  projectId,
  days,
}: {
  projectId: string;
  days: number;
}) {
  const { data, error } = useApi<UsageInfo>(
    `/api/p/${encodeURIComponent(projectId)}/board/skills/usage?days=${days}`,
  );
  return (
    <>
      <h3 className="mx-h">{t("integrations.skills.byModel")}</h3>
      {error && <p className="small muted">{error}</p>}
      {data && data.skills === 0 && (
        <p className="small muted">{t("integrations.skills.noSkillsProject")}</p>
      )}
      {data && data.skills > 0 && data.total.sessions === 0 && (
        <p className="small muted">{t("integrations.skills.noSessions")}</p>
      )}
      {data && data.skills > 0 && data.total.sessions > 0 && (
        <>
          <p className="small">
            {t("integrations.skills.callsSummary", {
              calls: data.total.skillCalls,
              sessions: data.total.sessions,
              perTask: fmtNumber(data.total.callsPerTask, { minimumFractionDigits: 2, maximumFractionDigits: 2 }),
              missed: data.total.missed,
            })}
            <span className="muted">
              {" "}
              · {t("integrations.skills.checklistsMode", { mode: MODE[data.mode] })}
              {data.essential.length > 0
                ? ` (${data.essential.join(", ")})`
                : ""}
            </span>
          </p>
          <div className="mx-scroll">
            <table className="mx-table small">
              <thead>
                <tr>
                  <th>{t("integrations.skills.colModel")}</th>
                  <th>{t("integrations.skills.colSessions")}</th>
                  <th title={t("integrations.skills.colPerTaskTitle")}>{t("integrations.skills.colPerTask")}</th>
                  <th>{t("integrations.skills.colTop")}</th>
                  <th title={t("integrations.skills.colVerifyTitle")}>
                    verify
                  </th>
                  <th title={t("integrations.skills.colBugfixTitle")}>bug-fix</th>
                  <th title={t("integrations.skills.colKeywordsTitle")}>
                    {t("integrations.skills.colKeywords")}
                  </th>
                </tr>
              </thead>
              <tbody>
                {data.models.map((m) => (
                  <tr key={m.model}>
                    <td>
                      {m.model}
                      {!m.claude && (
                        <span className="chip tiny sk-nc">{t("integrations.skills.nonClaude")}</span>
                      )}
                    </td>
                    <td>{m.sessions}</td>
                    <td>{fmtNumber(m.callsPerTask, { minimumFractionDigits: 2, maximumFractionDigits: 2 })}</td>
                    <td>{top3(m.top)}</td>
                    <td>{frac(m.verifyMissed, m.verifyExpected)}</td>
                    <td>{frac(m.bugMissed, m.bugTasks)}</td>
                    <td>{frac(m.keywordMissed, m.keywordExpected)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <p className="small muted">
            {t("integrations.skills.missedNote")}
          </p>
        </>
      )}
    </>
  );
}
