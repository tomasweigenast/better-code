import { useEffect, useState } from "react";
import { api } from "../api";
import { AgentPicker, useBackends, type AgentValue } from "./AgentPicker";
import { CompactPicker } from "./CompactPicker";
import { ACPPolicyPicker, PipelineEditor, type Groups } from "./PipelineEditor";
import { Button, Checkbox, Field, IconButton, Input, Select, X } from "../ui";
import type { CheckAgentEdit, CheckRole, Compact, PlanView, StageEdit, StageView } from "../types";

// widest returns how many stages share a dependency level at most: a rough
// count of the stages that could run at the same time.
function widest(stages: StageView[]): number {
  const byId = Object.fromEntries(stages.map((s) => [s.id, s]));
  const depth: Record<string, number> = {};
  const visit = (id: string, seen: Set<string>): number => {
    if (depth[id] !== undefined) return depth[id];
    if (seen.has(id)) return 0;
    seen.add(id);
    const deps = byId[id]?.depends_on ?? [];
    depth[id] = deps.length ? Math.max(...deps.map((d) => visit(d, seen) + 1)) : 0;
    return depth[id];
  };
  const count: Record<number, number> = {};
  stages.forEach((s) => {
    const lvl = visit(s.id, new Set());
    count[lvl] = (count[lvl] ?? 0) + 1;
  });
  return Math.max(1, ...Object.values(count));
}

type Form = {
  max_parallel: number; on_done: string; executor: string; backend: string; model: string; effort: string;
  permission_mode: string; tests_by: string; steps: Groups; max_rounds: number; compact: Compact | null;
  finish: string[]; merge_branch: string; pr_base: string;
};

const CHECK_ROLES = ["review", "tests"] as const;
const AGENT_FIELDS = ["backend", "model", "effort", "acp_policy"] as const;
const PERMISSIONS = ["auto", "acceptEdits", "dontAsk", "bypassPermissions", "manual"];

const FINISH = ["commit", "merge", "tests", "push", "pr", "clean"] as const;
const FINISH_HELP: Record<string, string> = {
  commit: "Commit each stage on its branch once approved",
  merge: "The main session merges the stage branches",
  tests: "The main session runs the tests and the build",
  push: "Push the merged branch",
  pr: "Open a pull request (merges into its own branch, pushes it)",
  clean: "Remove the stage worktrees",
};
// What each step needs, and what turning it off takes with it.
const NEEDS: Record<string, string[]> = { merge: ["commit"], push: ["commit", "merge"], pr: ["commit", "merge", "push"] };

function toggleFinish(cur: string[], step: string): string[] {
  const set = new Set(cur);
  if (set.has(step)) {
    set.delete(step);
    for (const [k, needs] of Object.entries(NEEDS)) if (needs.includes(step)) set.delete(k);
  } else {
    set.add(step);
    for (const n of NEEDS[step] ?? []) set.add(n);
  }
  return FINISH.filter((x) => set.has(x));
}

// PlanSettings edits the plan-wide options: how many stages run at once and
// the defaults every stage that has not started (and sets nothing itself)
// uses. Shown before starting a plan, and while it runs. One column; fields
// with short values pair up when the panel is wide enough.
export function PlanSettings({ plan, onClose, onStart, act }: {
  plan: PlanView; onClose: () => void; onStart?: () => void;
  act: (fn: () => Promise<unknown>) => Promise<void>;
}) {
  const backends = useBackends({ plan: plan.id });
  const d = plan.defaults ?? {};
  const stepsSet = d.steps !== undefined;
  const initial = (): Form => ({
    max_parallel: plan.max_parallel, on_done: d.on_done || "auto", executor: d.executor || "session",
    backend: d.backend ?? "", model: d.model ?? "", effort: d.effort ?? "", permission_mode: d.permission_mode ?? "",
    tests_by: d.tests_by ?? "",
    steps: (d.steps ?? []).map((g) => g.map((s) => ({ ...s }))), max_rounds: d.max_rounds ?? 2,
    compact: d.compact ?? null,
    finish: [...plan.finish_cfg], merge_branch: plan.merge_branch ?? "", pr_base: plan.pr_base ?? "",
  });
  const key = JSON.stringify(initial());
  const [ed, setEd] = useState<Form>(initial);
  const [stepsTouched, setStepsTouched] = useState(false);
  const [checkEdits, setCheckEdits] = useState<Partial<Record<CheckRole, CheckAgentEdit>>>({});
  const checkKey = JSON.stringify(plan.check_agents ?? {});
  useEffect(() => setCheckEdits({}), [checkKey]);
  const agentValue = (role: CheckRole): AgentValue => {
    const agent = { ...plan.check_agents?.[role], ...checkEdits[role] };
    return { backend: agent.backend ?? "", model: agent.model ?? "", effort: agent.effort ?? "" };
  };
  const updateCheck = (role: CheckRole, patch: CheckAgentEdit) =>
    setCheckEdits((prev) => ({ ...prev, [role]: { ...prev[role], ...patch } }));
  const checkChanges: NonNullable<StageEdit["check_agents"]> = {};
  for (const role of CHECK_ROLES) {
    const edit = checkEdits[role];
    if (!edit) continue;
    const patch: CheckAgentEdit = {};
    for (const field of AGENT_FIELDS) {
      if (edit[field] !== undefined && (edit.all || edit[field] !== (plan.check_agents?.[role]?.[field] ?? ""))) {
        Object.assign(patch, { [field]: edit[field] });
      }
    }
    if (Object.keys(patch).length) checkChanges[role] = { ...patch, all: edit.all };
  }
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => { setEd(initial()); setStepsTouched(false); }, [key]);
  const base = initial();
  const dirty = JSON.stringify(ed) !== key || Object.keys(checkChanges).length > 0;
  const set = <K extends keyof Form>(k: K, v: Form[K]) => setEd({ ...ed, [k]: v });
  const width = widest(plan.stages);
  const editable = !plan.complete;

  // Only the fields that changed are sent, so untouched defaults stay unset.
  const save = () => {
    const out: StageEdit = {};
    if (Object.keys(checkChanges).length) out.check_agents = checkChanges;
    (Object.keys(ed) as (keyof Form)[]).forEach((k) => {
      if (JSON.stringify(ed[k]) !== JSON.stringify(base[k])) (out as Record<string, unknown>)[k] = ed[k];
    });
    if ("compact" in out && !out.compact) out.compact = { after_steps: false, threshold: -1 };
    return act(async () => {
      const reply = await api.editDefaults(plan.id, out);
      setCheckEdits({});
      return reply;
    });
  };

  return (
    <section className="pane-panel plan-settings" aria-label={`Settings of ${plan.title || plan.id}`}>
      <header className="pane-head">
        <div className="pane-title">
          <h4>Plan settings</h4>
          <p className="muted">{plan.started ? "Changes apply to stages that have not started." : "Set it up, then start the plan."}</p>
        </div>
        <IconButton label="Close plan settings" icon={<X size={16} aria-hidden />} onClick={onClose} />
      </header>

      <div className="pane-body">
        <div className="pane-grid">
          <Field label="Stages at once">
            {({ id }) => (
              <Input id={id} type="number" min={1} max={20} value={ed.max_parallel} disabled={!editable}
                onChange={(e) => set("max_parallel", Math.max(1, Number(e.target.value) || 1))} />
            )}
          </Field>
          <div className="pane-wide">
            <p className="muted small">
              Up to {width} stage{width === 1 ? "" : "s"} of this plan can run side by side.
              {ed.max_parallel > 4 && " Each one is a full Claude session: more at once spends tokens and rate limit faster."}
            </p>
          </div>
        </div>
        <Checkbox checked={ed.on_done === "ask"} disabled={!editable} onCheckedChange={(c) => set("on_done", c ? "ask" : "auto")}
          label="Wait for my OK after every stage" />

        <section className="pane-group" aria-label="Stage defaults">
          <h5>Stage defaults</h5>
          <div className="pane-grid">
            <Field label="Runs as">
              {({ id }) => (
                <Select id={id} block disabled={!editable} value={ed.executor} onChange={(v) => set("executor", v)} options={[
                  { value: "session", label: "Interactive Claude session" },
                  { value: "headless", label: "Headless backend" },
                ]} />
              )}
            </Field>
            <AgentPicker backends={backends} defaultLabel="default" backendDefault="claude" disabled={!editable}
              showBackend={ed.executor === "headless"}
              value={{ backend: ed.executor === "session" ? "" : ed.backend, model: ed.model, effort: ed.effort }}
              onChange={(p) => setEd({ ...ed, ...p })} />
            {ed.executor === "session" && (
              <Field label="Permissions">
                {({ id }) => (
                  <Select id={id} block disabled={!editable} value={ed.permission_mode} onChange={(v) => set("permission_mode", v)}
                    options={[{ value: "", label: "default (auto)" }, ...PERMISSIONS.map((x) => ({ value: x, label: x }))]} />
                )}
              </Field>
            )}
            <Field label="Tests written by" hint="Who writes the tests when a stage runs the tests check.">
              {({ id }) => (
                <Select id={id} block disabled={!editable} value={ed.tests_by} onChange={(v) => set("tests_by", v)} options={[
                    { value: "", label: "default (check)" },
                    { value: "check", label: "check (the implementer writes none)" },
                    { value: "implementer", label: "implementer (the check audits)" },
                  ]} />
              )}
            </Field>
          </div>
        </section>

        <section className="pane-group" aria-label="Check agents">
          <h5>Check agents</h5>
          {CHECK_ROLES.map((role) => {
            const label = role === "review" ? "Review" : "Tests";
            const count = plan.pending_checks?.[role] ?? { inherited: 0, explicit: 0 };
            const value = agentValue(role);
            const edit = checkEdits[role];
            return (
              <section key={role} aria-label={label} className="pane-subgroup">
                <strong>{label}</strong>
                <p className="muted small">{count.inherited} pending steps inherit this agent · {count.explicit} have their own settings</p>
                <div className="pane-grid">
                  <AgentPicker backends={backends} value={value} disabled={!editable} onChange={(patch) => updateCheck(role, patch)} />
                  {role === "tests" && (
                    <ACPPolicyPicker value={edit?.acp_policy ?? plan.check_agents?.tests?.acp_policy}
                      inherited="Backend default" onChange={(acp_policy) => updateCheck(role, { acp_policy })} />
                  )}
                </div>
                {count.explicit > 0 && (
                  <Checkbox checked={!!edit?.all} disabled={!editable} onCheckedChange={(c) => updateCheck(role, { all: c })}
                    label={`Apply to all pending ${label} steps`} />
                )}
                {edit?.all && (
                  <div className="pane-grid" aria-label={`${label} fields to apply`}>
                    {AGENT_FIELDS.filter((field) => role === "tests" || field !== "acp_policy").map((field) => (
                      <Checkbox key={field} checked={edit[field] !== undefined} label={`Apply ${field}`}
                        onCheckedChange={(c) => updateCheck(role, { [field]: c ? (field === "acp_policy" ? plan.check_agents?.tests?.acp_policy ?? "" : value[field]) : undefined })} />
                    ))}
                  </div>
                )}
              </section>
            );
          })}
        </section>

        <section className="pane-group" aria-label="Steps after each stage">
          <h5>Steps after each stage</h5>
          {!stepsSet && !stepsTouched && (
            <p className="muted small">Not set: stages use their own steps, or the project's.</p>
          )}
          <PipelineEditor groups={ed.steps} onChange={(g) => { setStepsTouched(true); set("steps", g); }} backends={backends}
            empty="No steps: stages move on after the agent confirms completion." />
          <div className="pane-grid">
            <Field label="Fix rounds" hint="How many times a RISK or a failing check goes back to the stage agent before you decide.">
              {({ id, describedBy }) => (
                <Input id={id} type="number" min={0} max={10} value={ed.max_rounds} disabled={!editable} aria-describedby={describedBy}
                  onChange={(e) => set("max_rounds", Number(e.target.value))} />
              )}
            </Field>
          </div>
          <CompactPicker value={ed.compact} onChange={(c) => set("compact", c)} inherit="Project setting" />
        </section>

        <section className="pane-group" aria-label="When every stage is done">
          <h5>When every stage is done</h5>
          <p className="muted small">bc hands these to the session that started the plan, which reports each one back.</p>
          <div className="pane-checks">
            {FINISH.map((f) => (
              <Checkbox key={f} checked={ed.finish.includes(f)} disabled={!editable} onCheckedChange={() => set("finish", toggleFinish(ed.finish, f))}
                label={f} description={FINISH_HELP[f]} />
            ))}
          </div>
          {!ed.finish.includes("commit") && <p className="muted small">Without commit the work stays in the worktrees, and no stage can depend on another.</p>}
          {ed.finish.includes("pr") && (
            <div className="pane-grid">
              <Field label="PR branch">
                {({ id }) => <Input id={id} mono value={ed.merge_branch} placeholder={`plan/${plan.id}`} onChange={(e) => set("merge_branch", e.target.value)} />}
              </Field>
              <Field label="PR base">
                {({ id }) => <Input id={id} mono value={ed.pr_base} placeholder="the branch checked out then" onChange={(e) => set("pr_base", e.target.value)} />}
              </Field>
            </div>
          )}
        </section>
      </div>

      {editable ? (
        <footer className="pane-foot">
          <Button variant="primary" disabled={!dirty} onClick={save}>Save settings</Button>
          {dirty && <Button onClick={() => { setEd(initial()); setStepsTouched(false); setCheckEdits({}); }}>Undo</Button>}
          {onStart && <Button variant="primary" disabled={dirty} onClick={onStart}
            title={dirty ? "Save or undo your changes first" : "Start the plan"}>Start plan</Button>}
        </footer>
      ) : (
        <p className="pane-foot muted small">The plan finished, its settings can no longer change.</p>
      )}
    </section>
  );
}
