import { useEffect, useState } from "react";
import { api } from "../api";
import { useBackends } from "./AgentPicker";
import { CompactPicker } from "./CompactPicker";
import { PipelineEditor, type Groups } from "./PipelineEditor";
import { Button, Checkbox, Field, IconButton, Input, X } from "../ui";
import type { Compact, PlanView, StageView } from "../types";

// StepsEditor edits what happens between a stage and the ones after it: the
// steps that run once its turn ends (groups in series, steps of a group in
// parallel), whether you confirm before moving on, and the fix rounds.
export function StepsEditor({ plan, from, next, onClose, act }: {
  plan: PlanView; from: StageView; next: StageView[];
  onClose: () => void; act: (fn: () => Promise<unknown>) => Promise<void>;
}) {
  const backends = useBackends({ plan: plan.id });
  const editable = from.status === "pending" && !plan.complete;
  const initial = () => ({
    steps: (from.step_settings ?? from.steps ?? []).map((g) => g.map((s) => ({ ...s }))) as Groups,
    on_done: from.on_done || "auto",
    max_rounds: from.max_rounds ?? 2,
    compact: (from.compact ?? null) as Compact | null,
  });
  const key = JSON.stringify(initial());
  const [ed, setEd] = useState(initial);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => setEd(initial()), [key]);
  const dirty = JSON.stringify(ed) !== key;
  const stepsChanged = JSON.stringify(ed.steps) !== JSON.stringify(initial().steps);
  const after = next.length ? next.map((s) => s.title || s.id).join(", ") : "the end of the plan";
  const name = from.title || from.id;

  return (
    <section className="pane-panel steps-editor" aria-label={`Between ${from.id} and ${after}`}>
      <header className="pane-head">
        <div className="pane-title">
          <h4>{name} → {after}</h4>
          <p className="muted">
            Runs when {name} finishes its turn{next.length ? `, before ${after} can start` : ""}.
            {next.length > 1 && " The same steps apply to every stage that follows it."}
          </p>
        </div>
        <IconButton label="Close steps" icon={<X size={16} aria-hidden />} onClick={onClose} />
      </header>

      <div className="pane-body">
        <Checkbox checked={ed.on_done === "ask"} disabled={!editable}
          onCheckedChange={(c) => setEd({ ...ed, on_done: c ? "ask" : "auto" })} label="Wait for my OK before moving on" />

        <PipelineEditor groups={ed.steps} onChange={(g) => setEd({ ...ed, steps: g })} backends={backends}
          empty="No steps: the stage moves on as soon as its turn ends." />

        <div className="pane-grid">
          <Field label="Fix rounds" hint="How many times a RISK or a failing check goes back to the stage agent before you decide.">
            {({ id, describedBy }) => (
              <Input id={id} type="number" min={0} max={10} value={ed.max_rounds} disabled={!editable} aria-describedby={describedBy}
                onChange={(e) => setEd({ ...ed, max_rounds: Number(e.target.value) })} />
            )}
          </Field>
        </div>
        <CompactPicker value={ed.compact} onChange={(c) => setEd({ ...ed, compact: c })} inherit="Plan or project setting" />
        {!editable && <p className="muted small">{name} already started, so its steps can no longer change.</p>}
      </div>

      {editable && (
        <footer className="pane-foot">
          <Button variant="primary" disabled={!dirty}
            onClick={() => act(() => api.editStage(plan.id, from.id,
              { ...ed, steps: stepsChanged ? ed.steps : undefined, compact: ed.compact ?? { after_steps: false, threshold: -1 } }))}>Save steps</Button>
          {dirty && <Button onClick={() => setEd(initial())}>Undo</Button>}
        </footer>
      )}
    </section>
  );
}
