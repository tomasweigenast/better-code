import { useEffect, useState } from "react";
import { api } from "../api";
import { AgentPicker, useBackends, type AgentValue } from "./AgentPicker";
import { PromptDialog } from "./PromptDialog";
import { SwitchAgent } from "./SwitchAgent";
import { Button, Field, IconButton, Select, X } from "../ui";
import type { Agent, PlanView, StageEdit, StageView } from "../types";
import { ago, humanize } from "../format";

const PERMISSIONS = ["auto", "acceptEdits", "dontAsk", "bypassPermissions", "manual"];

// StagePanel shows a stage's prompt and options; pending stages can be edited.
export function StagePanel({ plan, stage: s, now, live, steps, selected, onSelect, onSteps, onOutput, onClose, act }: {
  plan: PlanView; stage: StageView; now: number; live: boolean;
  steps: Agent[]; selected: string | null; onSelect: (id: string) => void; onSteps: () => void;
  onOutput: () => void; onClose: () => void; act: (fn: () => Promise<unknown>) => Promise<void>;
}) {
  const backends = useBackends({ plan: plan.id });
  const stopped = ["failed", "cancelled", "interrupted", "blocked"].includes(s.status);
  const editable = (s.status === "pending" || stopped) && !plan.complete;
  const running = s.status === "running";
  const [switching, setSwitching] = useState(false);
  const initial = (): StageEdit => ({
    executor: s.executor, backend: s.backend ?? "", model: s.model ?? "", effort: s.effort ?? "",
    permission_mode: s.permission_mode ?? "", tests_by: s.tests_by ?? "", prompt: s.prompt ?? "",
  });
  const [ed, setEd] = useState<StageEdit>(initial);
  const key = JSON.stringify(initial());
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => setEd(initial()), [key]);
  const dirty = JSON.stringify(ed) !== key;
  const set = (k: keyof StageEdit, v: unknown) => setEd({ ...ed, [k]: v });
  const checkpoint = s.kind === "checkpoint";
  const headless = ed.executor === "headless";

  return (
    <section className="pane-panel stage-panel" aria-label={`Stage ${s.id}`}>
      <header className="pane-head">
        <div className="pane-title">
          <h4>{s.title || s.id}</h4>
          <p className="muted">
            {checkpoint ? "Checkpoint" : "Task"}, {humanize(s.status)}{s.started ? `, started ${ago(s.started, now)}` : ""}
            {s.attempts && s.attempts > 1 ? `, attempt ${s.attempts}` : ""}
          </p>
          {s.error && <p className="error">{s.error}</p>}
        </div>
        <IconButton label="Close stage" icon={<X size={16} aria-hidden />} onClick={onClose} />
      </header>
      <div className="pane-body">
        {(running || live || s.worktree) && (
          <div className="pane-actions">
            {running && <Button onClick={() => setSwitching(!switching)} aria-expanded={switching}
              title="Hand this stage's work to another agent (it continues from the worktree)">Switch agent</Button>}
            {running && <Button variant="danger-ghost" onClick={() => act(() => api.plan(plan.id, "cancel", s.id))}
              title="Stop only this stage (Retry runs it again)">Cancel stage</Button>}
            {live && <Button onClick={onOutput}>Show output</Button>}
            {s.worktree && <Button onClick={() => act(() => api.open(s.worktree!))}
              title={`Open ${s.worktree} in your editor (Settings, General)`}>Open in editor</Button>}
          </div>
        )}
        {running && switching && (
          <SwitchAgent backends={backends} withExecutor={!checkpoint} executor={s.executor}
            initial={{ backend: s.backend ?? "", model: s.model ?? "", effort: s.effort ?? "" }}
            onCancel={() => setSwitching(false)}
            onSubmit={(v) => act(() => api.switchStage(plan.id, s.id, v)).then(() => setSwitching(false))} />
        )}

        {steps.length > 0 && (
          <div className="pane-group">
            <span className="pane-label">Workflow steps</span>
            <div className="pane-chips">
              {steps.map((a) => (
                <Button key={a.id} size="sm" variant={a.id === selected ? "primary" : "default"} onClick={() => onSelect(a.id)}
                  aria-pressed={a.id === selected} title={`Show the ${a.role} output`}>
                  {a.role}{a.waiting ? ", stalled: pick an agent" : a.running ? ", running" : a.exit ? ", failed" : ", done"}
                </Button>
              ))}
            </div>
          </div>
        )}

        {(s.commits?.length ?? 0) > 0 && (
          <div className="pane-group">
            <span className="pane-label">Commits</span>
            <ul className="mono small pane-commits">{s.commits!.map((c) => <li key={c}>{c}</li>)}</ul>
          </div>
        )}

        <div className="pane-grid">
          {!checkpoint && (
            <Field label="Runs as">
              {({ id }) => (
                <Select id={id} block disabled={!editable} value={ed.executor ?? ""} onChange={(v) => set("executor", v)} options={[
                  { value: "session", label: "Interactive Claude session" },
                  { value: "headless", label: "Headless backend" },
                ]} />
              )}
            </Field>
          )}
          {ed.executor === "session" && !checkpoint && (
            <Field label="Permissions">
              {({ id }) => (
                <Select id={id} block disabled={!editable} value={ed.permission_mode ?? ""} onChange={(v) => set("permission_mode", v)}
                  options={[{ value: "", label: "plan default (auto)" }, ...PERMISSIONS.map((x) => ({ value: x, label: x }))]} />
              )}
            </Field>
          )}
          <AgentPicker disabled={!editable} backends={backends} defaultLabel="plan default" backendDefault="plan default"
            showBackend={headless || checkpoint}
            value={{ backend: ed.executor === "session" && !checkpoint ? "" : ed.backend ?? "", model: ed.model ?? "", effort: ed.effort ?? "" }}
            onChange={(p: Partial<AgentValue>) => setEd({ ...ed, ...p })} />
          {!checkpoint && (s.steps ?? []).some((g) => g.some((x) => x.role === "tests")) && (
            <Field label="Tests written by">
              {({ id }) => (
                <Select id={id} block disabled={!editable} value={ed.tests_by ?? ""} onChange={(v) => set("tests_by", v)} options={[
                  { value: "", label: "plan default" },
                  { value: "check", label: "check" },
                  { value: "implementer", label: "implementer" },
                ]} />
              )}
            </Field>
          )}
        </div>

        <div className="pane-group">
          <span className="pane-label">After the agent confirms completion</span>
          <p className="muted small">
            {(s.steps ?? []).map((g) => g.map((x) => x.name).join(" + ")).join(", then ") || "no steps"}
            {s.on_done === "ask" ? ", then waits for your OK" : ""}
          </p>
          <div><Button size="sm" onClick={onSteps}>Change steps</Button></div>
        </div>

        {(editable || s.prompt) && <PromptDialog
          title={checkpoint ? "What the checks are asked" : "Prompt"}
          prompt={editable ? ed.prompt ?? "" : s.prompt ?? ""}
          onApply={editable ? (prompt) => set("prompt", prompt) : undefined}
        />}
        {!editable && <p className="muted small">{running ? "A running stage changes agent with Switch agent." : "Only stages that are not running nor done can be changed."}</p>}
      </div>
      {editable && (
        <footer className="pane-foot">
          <Button variant="primary" disabled={!dirty} onClick={() => act(() => api.editStage(plan.id, s.id, ed))}>Save stage</Button>
          {stopped && (
            <Button onClick={() => act(async () => {
              if (dirty) await api.editStage(plan.id, s.id, ed);
              await api.plan(plan.id, "retry", s.id);
            })}>{dirty ? "Save and retry" : "Retry"}</Button>
          )}
          {dirty && <Button onClick={() => setEd(initial())}>Undo</Button>}
        </footer>
      )}
    </section>
  );
}

// MultiEdit sets the agent of several pending stages at once. Only the
// fields the user touched are sent.
export function MultiEdit({ plan, stages, onClose, act }: {
  plan: PlanView; stages: StageView[]; onClose: () => void; act: (fn: () => Promise<unknown>) => Promise<void>;
}) {
  const backends = useBackends({ plan: plan.id });
  const [value, setValue] = useState<AgentValue>({ backend: "", model: "", effort: "" });
  const [touched, setTouched] = useState<ReadonlySet<keyof AgentValue>>(new Set());
  const editable = stages.filter((s) => (s.status === "pending" || ["failed", "cancelled", "interrupted", "blocked"].includes(s.status)) && !plan.complete);
  const change = (patch: Partial<AgentValue>) => {
    setValue({ ...value, ...patch });
    setTouched(new Set([...touched, ...(Object.keys(patch) as (keyof AgentValue)[])]));
  };
  const apply = () => {
    const patch: Partial<AgentValue> = {};
    for (const k of touched) patch[k] = value[k];
    return act(async () => {
      for (const s of editable) await api.editStage(plan.id, s.id, patch as StageEdit);
    }).then(onClose);
  };
  return (
    <section className="pane-panel" aria-label={`Agent for ${stages.length} stages`}>
      <header className="pane-head">
        <div className="pane-title">
          <h4>{stages.length} stage{stages.length === 1 ? "" : "s"} selected</h4>
          <p className="muted">{editable.length === stages.length ? "Only the fields you change are set." : `${stages.length - editable.length} already started and will be left as they are.`}</p>
        </div>
        <IconButton label="Close" icon={<X size={16} aria-hidden />} onClick={onClose} />
      </header>
      <div className="pane-body">
        <ul className="mono small pane-commits">{stages.map((s) => <li key={s.id}>{s.title || s.id}</li>)}</ul>
        <div className="pane-grid">
          <AgentPicker backends={backends} value={value} backendDefault="plan default" defaultLabel="plan default"
            showBackend onChange={change} disabled={!editable.length} />
        </div>
      </div>
      <footer className="pane-foot">
        <Button variant="primary" disabled={!touched.size || !editable.length} onClick={apply}>
          Apply to {editable.length} stage{editable.length === 1 ? "" : "s"}
        </Button>
        <Button onClick={onClose}>Cancel</Button>
      </footer>
    </section>
  );
}
