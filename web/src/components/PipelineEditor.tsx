import { useState } from "react";
import { ChevronDown, ChevronUp, X } from "lucide-react";
import { AgentPicker } from "./AgentPicker";
import type { BackendInfo, Step } from "../types";
import { Checkbox, Field, IconButton, Input, Select, Textarea, cx, type SelectOption } from "../ui";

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
  const presetOpts: SelectOption[] = PRESETS.map((p) => ({ value: p.role, label: p.label, title: p.hint }));

  return (
    <div className="pl-wrap">
      {groups.length === 0 ? (
        <p className="muted small pl-empty">{empty}</p>
      ) : (
        <ol className="pl-list">
          {groups.map((g, gi) => (
            <li key={gi} className="pl-row">
              <div className="pl-order">
                <span className="pl-no" aria-hidden>{gi + 1}</span>
                <IconButton size="sm" label="Run earlier" icon={<ChevronUp size={13} aria-hidden />} disabled={gi === 0} onClick={() => move(gi, -1)} />
                <IconButton size="sm" label="Run later" icon={<ChevronDown size={13} aria-hidden />} disabled={gi === groups.length - 1} onClick={() => move(gi, 1)} />
              </div>
              <div className="pl-steps">
                {g.map((s) => (
                  <span key={s.name} className={cx("pl-step", `r-${s.role}`, open === s.name && "open")}>
                    <button type="button" className="pl-main" onClick={() => setOpen(open === s.name ? null : s.name)}
                      aria-expanded={open === s.name} title="Change this step">
                      <span className="pl-name">{s.name}</span>
                      {s.role === "custom" && s.edits ? <span className="pl-tag">edits files</span> : null}
                      {s.backend || s.model ? <span className="pl-agent">{[s.backend, s.model].filter(Boolean).join(" ")}</span> : null}
                    </button>
                    <button type="button" className="pl-x" onClick={() => remove(s.name)} aria-label={`Remove ${s.name}`} title={`Remove ${s.name}`}>
                      <X size={12} aria-hidden />
                    </button>
                  </span>
                ))}
                <Select size="sm" value="" onChange={(role) => add(gi, role)} options={presetOpts} placeholder="+ At the same time"
                  aria-label="Add a step that runs at the same time" />
              </div>
            </li>
          ))}
        </ol>
      )}
      <div className="pl-append">
        <Select size="sm" value="" onChange={(role) => add(null, role)} options={presetOpts}
          placeholder={groups.length ? "+ Then" : "+ Add a step"} aria-label="Add a step that runs after the others" />
      </div>

      {editing && (
        <div className="pl-form" aria-label={`Step ${editing.name}`}>
          {editing.role === "custom" && (
            <>
              <Field label="Name">
                {({ id }) => <Input id={id} value={editing.name} maxLength={40} onChange={(e) => update(editing.name, { name: e.target.value })} />}
              </Field>
              <Checkbox checked={!!editing.edits} onCheckedChange={() => update(editing.name, { edits: !editing.edits })}
                label="Can edit files" description="Lets the agent change files in the worktree." className="step-edits" />
              <Field label="Instructions" className="wide">
                {({ id }) => (
                  <Textarea id={id} rows={5} value={editing.prompt ?? ""} placeholder="What should this agent check or do once the turn ends?"
                    onChange={(e) => update(editing.name, { prompt: e.target.value })} />
                )}
              </Field>
            </>
          )}
          {editing.role !== "custom" && (
            <p className="muted small wide">{PRESETS.find((p) => p.role === editing.role)?.hint}. Pick which agent runs it.</p>
          )}
          {editing.role === "tests" && (
            <div className="wide">
              <ACPPolicyPicker value={editing.acp_policy} onChange={(acp_policy) => update(editing.name, { acp_policy })} />
            </div>
          )}
          <AgentPicker backends={backends} defaultLabel={defaultLabel} backendDefault="claude (default)"
            value={{ backend: editing.backend ?? "", model: editing.model ?? "", effort: editing.effort ?? "" }}
            onChange={(p) => update(editing.name, p)} />
        </div>
      )}
    </div>
  );
}

export function ACPPolicyPicker({ value, onChange, inherited = "Inherit" }: {
  value?: Step["acp_policy"]; onChange: (value: NonNullable<Step["acp_policy"]>) => void; inherited?: string;
}) {
  return (
    <Field label="ACP approvals">
      {({ id }) => (
        <Select id={id} block value={value ?? ""} onChange={(v) => onChange(v as NonNullable<Step["acp_policy"]>)} options={[
          { value: "", label: inherited },
          { value: "auto", label: "Approve allowlisted operations, ask for others" },
          { value: "manual", label: "Ask on every permission request" },
          { value: "strict", label: "Approve allowlisted operations, deny others" },
        ]} />
      )}
    </Field>
  );
}
