import { useEffect, useState } from "react";
import { api } from "../api";
import type { PlanView, StageView, Step } from "../types";

type Groups = Step[][];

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

// StepsEditor edits what happens between a stage and the ones after it: the
// steps that run once its turn ends (groups in series, steps of a group in
// parallel), whether you confirm before moving on, and the fix rounds.
export function StepsEditor({ plan, from, next, onClose, act }: {
  plan: PlanView; from: StageView; next: StageView[];
  onClose: () => void; act: (fn: () => Promise<unknown>) => Promise<void>;
}) {
  const editable = from.status === "pending" && !plan.complete;
  const initial = () => ({
    steps: (from.steps ?? []).map((g) => g.map((s) => ({ ...s }))) as Groups,
    on_done: from.on_done || "auto",
    max_rounds: from.max_rounds ?? 2,
  });
  const key = JSON.stringify(initial());
  const [ed, setEd] = useState(initial);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => setEd(initial()), [key]);
  const [open, setOpen] = useState<string | null>(null);
  const dirty = JSON.stringify(ed) !== key;
  const groups = ed.steps;
  const setGroups = (g: Groups) => setEd({ ...ed, steps: g.filter((x) => x.length > 0) });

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
  const after = next.length ? next.map((s) => s.title || s.id).join(", ") : "the end of the plan";

  return (
    <section className="stage-panel steps-editor" aria-label={`Between ${from.id} and ${after}`}>
      <header className="stage-panel-head">
        <div>
          <h4>{from.title || from.id} → {after}</h4>
          <p className="muted">
            Runs when {from.title || from.id} finishes its turn{next.length ? `, before ${after} can start` : ""}.
            {next.length > 1 && " The same steps apply to every stage that follows it."}
          </p>
        </div>
        <button className="icon-btn" onClick={onClose} aria-label="Close">×</button>
      </header>

      <fieldset className="steps-form" disabled={!editable}>
        <label className="toggle">
          <input type="checkbox" checked={ed.on_done === "ask"}
            onChange={() => setEd({ ...ed, on_done: ed.on_done === "ask" ? "auto" : "ask" })} />
          Wait for my OK before moving on
        </label>

        <ol className="pipeline">
          {groups.map((g, gi) => (
            <li key={gi} className="pipe-group">
              <div className="pipe-steps">
                {g.map((s) => (
                  <span key={s.name} className={`pipe-step r-${s.role} ${open === s.name ? "open" : ""}`}>
                    <button type="button" className="pipe-step-main" onClick={() => setOpen(open === s.name ? null : s.name)}
                      aria-expanded={open === s.name} title="Change this step">
                      {s.name}{s.role === "custom" && s.edits ? ", edits files" : ""}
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
        {groups.length === 0 && <p className="muted small">No steps: the stage moves on as soon as its turn ends.</p>}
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
                  <textarea rows={5} value={editing.prompt ?? ""} placeholder="What should this agent check or do once the stage's turn ends?"
                    onChange={(e) => update(editing.name, { prompt: e.target.value })} />
                </label>
                <label className="toggle">
                  <input type="checkbox" checked={!!editing.edits} onChange={() => update(editing.name, { edits: !editing.edits })} />
                  Can edit files
                </label>
              </>
            )}
            <label>Backend
              <input list="bc-backends" value={editing.backend ?? ""} placeholder="claude" onChange={(e) => update(editing.name, { backend: e.target.value })} />
            </label>
            <label>Model
              <input list="bc-models" value={editing.model ?? ""} placeholder="default" onChange={(e) => update(editing.name, { model: e.target.value })} />
            </label>
            <label>Effort
              <select value={editing.effort ?? ""} onChange={(e) => update(editing.name, { effort: e.target.value })}>
                <option value="">default</option>
                {["low", "medium", "high", "xhigh", "max"].map((x) => <option key={x}>{x}</option>)}
              </select>
            </label>
          </div>
        )}

        <label className="rounds">Fix rounds
          <input type="number" min={0} max={10} value={ed.max_rounds} onChange={(e) => setEd({ ...ed, max_rounds: Number(e.target.value) })} />
          <span className="muted small">How many times a RISK or a failing check goes back to the stage agent before you decide.</span>
        </label>
      </fieldset>

      {editable ? (
        <div className="set-actions">
          <button className="btn primary" disabled={!dirty}
            onClick={() => act(() => api.editStage(plan.id, from.id, ed))}>Save steps</button>
          {dirty && <button className="btn" onClick={() => setEd(initial())}>Undo</button>}
        </div>
      ) : (
        <p className="muted small">{from.title || from.id} already started, so its steps can no longer change.</p>
      )}
      <datalist id="bc-backends">{["claude", "opencode", "cmd", "codex", "gemini"].map((b) => <option key={b} value={b} />)}</datalist>
      <datalist id="bc-models">{["opus", "sonnet", "haiku"].map((m) => <option key={m} value={m} />)}</datalist>
    </section>
  );
}
