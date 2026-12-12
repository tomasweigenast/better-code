import { useState } from "react";
import { AgentPicker } from "./AgentPicker";
import type { BackendInfo, Step } from "../types";

export type Groups = Step[][];

const PRESETS: { role: Step["role"]; label: string; hint: string }[] = [
  { role: "review", label: "Review", hint: "An independent reviewer reads the changes and flags problems" },
  { role: "tests", label: "Tests", hint: "Writes and runs tests for the changes" },
  { role: "custom", label: "Custom agent", hint: "An agent with your own instructions" },
];

function uniqueName(groups: Groups, base: string): string {
  const taken = new Set(groups.flat().map((s) => s.name));
  if (!taken.has(base)) return base;
  for (let i = 2; ; i++) if (!taken.has(`${base} ${i}`)) return `${base} ${i}`;
}

function newStep(groups: Groups, role: Step["role"]): Step {
  if (role === "custom") return { role, name: uniqueName(groups, "agent"), prompt: "" };
  return { role, name: uniqueName(groups, role) };
}

// PipelineEditor edits groups of steps: groups run in series, the steps of a
// group in parallel. Clicking a step opens its form (instructions for custom
// agents, backend, model and effort).
export function PipelineEditor({ groups, onChange, backends, empty, defaultLabel = "role default" }: {
  groups: Groups; onChange: (g: Groups) => void; backends: BackendInfo[];
  empty: string; defaultLabel?: string;
}) {
  const [open, setOpen] = useState<string | null>(null);
  const setGroups = (g: Groups) => onChange(g.filter((x) => x.length > 0));

  const add = (gi: number | null, role: string) => {
    if (!role) return;
    const st = newStep(groups, role as Step["role"]);
    if (gi === null) setGroups([...groups, [st]]);
    else setGroups(groups.map((g, i) => (i === gi ? [...g, st] : g)));
    if (role === "custom") setOpen(st.name);
  };
  const update = (name: string, patch: Partial<Step>) => {
    setGroups(groups.map((g) => g.map((s) => (s.name === name ? { ...s, ...patch } : s))));
    if (patch.name !== undefined) setOpen(patch.name);
  };
  const remove = (name: string) => setGroups(groups.map((g) => g.filter((s) => s.name !== name)));
  const move = (gi: number, d: number) => {
    const j = gi + d;
    if (j < 0 || j >= groups.length) return;
    const g = [...groups];
    [g[gi], g[j]] = [g[j], g[gi]];
    setGroups(g);
  };
  const editing = groups.flat().find((s) => s.name === open);

  return (
    <>
      <ol className="pipeline">
        {groups.map((g, gi) => (
          <li key={gi} className="pipe-group">
            <div className="pipe-steps">
              {g.map((s) => (
                <span key={s.name} className={`pipe-step r-${s.role} ${open === s.name ? "open" : ""}`}>
                  <button type="button" className="pipe-step-main" onClick={() => setOpen(open === s.name ? null : s.name)}
                    aria-expanded={open === s.name} title="Change this step">
                    {s.name}{s.role === "custom" && s.edits ? ", edits files" : ""}
                    {s.backend || s.model ? <span className="muted"> · {[s.backend, s.model].filter(Boolean).join(" ")}</span> : null}
                  </button>
                  <button type="button" className="pipe-x" onClick={() => remove(s.name)} aria-label={`Remove ${s.name}`}>×</button>
                </span>
              ))}
              <select className="pipe-add" value="" onChange={(e) => add(gi, e.target.value)} aria-label="Add a step that runs at the same time">
                <option value="">+ at the same time</option>
                {PRESETS.map((p) => <option key={p.role} value={p.role} title={p.hint}>{p.label}</option>)}
              </select>
            </div>
            <span className="pipe-move">
              <button type="button" className="mini icon" disabled={gi === 0} onClick={() => move(gi, -1)} aria-label="Run earlier">↑</button>
              <button type="button" className="mini icon" disabled={gi === groups.length - 1} onClick={() => move(gi, 1)} aria-label="Run later">↓</button>
            </span>
          </li>
        ))}
      </ol>
      {groups.length === 0 && <p className="muted small">{empty}</p>}
      <select className="pipe-add" value="" onChange={(e) => add(null, e.target.value)} aria-label="Add a step that runs after the others">
        <option value="">{groups.length ? "+ then" : "+ Add a step"}</option>
        {PRESETS.map((p) => <option key={p.role} value={p.role} title={p.hint}>{p.label}</option>)}
      </select>

      {editing && (
        <div className="step-form">
          {editing.role === "custom" && (
            <>
              <label>Name
                <input value={editing.name} maxLength={40} onChange={(e) => update(editing.name, { name: e.target.value })} />
              </label>
              <label className="wide">Instructions
                <textarea rows={5} value={editing.prompt ?? ""} placeholder="What should this agent check or do once the turn ends?"
                  onChange={(e) => update(editing.name, { prompt: e.target.value })} />
              </label>
              <label className="toggle wide">
                <input type="checkbox" checked={!!editing.edits} onChange={() => update(editing.name, { edits: !editing.edits })} />
                Can edit files
              </label>
            </>
          )}
          {editing.role !== "custom" && (
            <p className="muted small wide">{PRESETS.find((p) => p.role === editing.role)?.hint}. Pick which agent runs it:</p>
          )}
          {editing.role === "tests" && (
            <ACPPolicyPicker value={editing.acp_policy} onChange={(acp_policy) => update(editing.name, { acp_policy })} />
          )}
          <AgentPicker backends={backends} defaultLabel={defaultLabel} backendDefault="claude (default)"
            value={{ backend: editing.backend ?? "", model: editing.model ?? "", effort: editing.effort ?? "" }}
            onChange={(p) => update(editing.name, p)} />
        </div>
      )}
    </>
  );
}


export function ACPPolicyPicker({ value, onChange, inherited = "Inherit" }: {
  value?: Step["acp_policy"]; onChange: (value: NonNullable<Step["acp_policy"]>) => void; inherited?: string;
}) {
  return (
    <label>ACP approvals
      <select value={value ?? ""} onChange={(e) => onChange(e.target.value as NonNullable<Step["acp_policy"]>)}>
        <option value="">{inherited}</option>
        <option value="auto">Approve allowlisted operations, ask for others</option>
        <option value="manual">Ask on every permission request</option>
        <option value="strict">Approve allowlisted operations, deny others</option>
      </select>
    </label>
  );
}
