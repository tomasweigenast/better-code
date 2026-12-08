import { useEffect, useState } from "react";
import { settings } from "../../api";
import { useBackends } from "../AgentPicker";
import { PipelineEditor } from "../PipelineEditor";
import type { ProjectConfig, ProjectSettings } from "../../types";
import { Choice, OrderedChecklist, Section, StatusLine, useLoad, useSave } from "./controls";

const AFTER_APPROVAL = [
  { value: "commit", label: "Commit", help: "Claude commits the changes locally with a Conventional Commits message." },
  { value: "clear", label: "Clear the context", help: "Sends /clear so the next task starts with a fresh context." },
  { value: "next", label: "Send the next prompt", help: "Pastes the next prompt waiting in the project's queue." },
];

const HOLD = [
  { value: "push", help: "Never push to a remote." },
  { value: "tag", help: "Never create tags." },
  { value: "merge", help: "Never merge branches." },
];

export function Projects() {
  const { data, error, reload } = useLoad(settings.projects);
  const [root, setRoot] = useState<string | null>(null);
  const list = data?.projects ?? [];
  const cur: ProjectSettings | undefined = list.find((p) => p.root === root) ?? list[0];
  if (error) return <p className="error">{error}</p>;
  if (!data) return <p className="muted">Loading…</p>;
  if (!cur) return <p className="muted">No projects yet. A project shows up here after its first <code>bc run</code>, <code>bc config</code> or plan.</p>;
  return (
    <div className="set-stack">
      <section className="set-card">
        <div className="set-row">
          <label className="field grow">
            <span>Project</span>
            <select value={cur.root} onChange={(e) => setRoot(e.target.value)}>
              {list.map((p) => <option key={p.root} value={p.root}>{p.name} ({p.root})</option>)}
            </select>
          </label>
        </div>
        <p className="muted small">
          {cur.stored ? <span className="badge">Customized</span> : <span className="badge neutral">Using defaults</span>}{" "}
          What bc does after every turn Claude finishes in this project: checks, approval and what happens next.
        </p>
      </section>
      <ProjectForm key={cur.root} project={cur} reload={reload} />
    </div>
  );
}

function same(a: unknown, b: unknown) {
  return JSON.stringify(a) === JSON.stringify(b);
}

function ProjectForm({ project, reload }: { project: ProjectSettings; reload: () => Promise<void> }) {
  const backends = useBackends({ project: project.root });
  const [form, setForm] = useState<ProjectConfig>(project.config);
  const [customCommit, setCustomCommit] = useState(project.config.commit_prompt !== "");
  const [armed, setArmed] = useState(false);
  const save = useSave();
  useEffect(() => {
    setForm(project.config);
    setCustomCommit(project.config.commit_prompt !== "");
  }, [project.config]);
  const dirty = !same(form, project.config) || customCommit !== (project.config.commit_prompt !== "");
  const edit = (f: Partial<ProjectConfig>) => {
    setForm({ ...form, ...f });
    save.setStatus(null);
    setArmed(false);
  };
  const def = project.defaults;

  const submit = () => save.run(async () => {
    if (customCommit && !form.commit_prompt.trim()) throw new Error("Write the custom commit prompt, or choose the default one.");
    await settings.saveProject(project.root, { ...form, commit_prompt: customCommit ? form.commit_prompt : "" });
    await reload();
  }, "Saved. It applies from the next turn.");
  const reset = () => {
    if (!armed) { setArmed(true); return; }
    setArmed(false);
    save.run(async () => { await settings.resetProject(project.root); await reload(); }, "Defaults restored");
  };

  return (
    <section className="set-card">
      <Section title="Checks after each turn"
        help={<>Agents that check Claude's work every time it finishes a turn. Steps in the same row run at the same time; rows run
          one after the other. Click a step to choose its backend, model and effort. Default: {def.steps.map((g) => g.map((s) => s.name).join(" + ")).join(", then ") || "none"}.</>}>
        <PipelineEditor groups={form.steps} onChange={(steps) => edit({ steps })} backends={backends}
          empty="No checks: the turn goes straight to approval." />
      </Section>

      <Section title="When the checks finish" help="Whether bc waits for you before running the steps after approval.">
        <Choice name="on_done" value={form.on_done as "ask" | "auto"} onChange={(on_done) => edit({ on_done })} options={[
          { value: "ask", label: "Wait for my OK", help: <>Approve or reject from the dashboard, Telegram or <code>bc workflow approve</code>.</> },
          { value: "auto", label: "Approve automatically", help: "Moves on by itself when the checks leave no RISK findings or failing tests." },
        ]} />
      </Section>

      <Section title="Fix rounds" help="How many times findings or failing tests go back to Claude for a fix before the result is handed to you.">
        <label className="field inline">
          <input type="number" min={0} max={10} value={form.max_review_rounds}
            onChange={(e) => edit({ max_review_rounds: Math.max(0, Number(e.target.value)) })} />
          <span>{form.max_review_rounds === 0 ? "Never: you decide right away" : `Up to ${form.max_review_rounds} round${form.max_review_rounds === 1 ? "" : "s"}`} (default {def.max_review_rounds})</span>
        </label>
      </Section>

      <Section title="After approval" help="What happens once the turn is approved. Checked steps run in the order shown; use the arrows to change it.">
        <OrderedChecklist value={form.after_approval} onChange={(after_approval) => edit({ after_approval })} options={AFTER_APPROVAL} />
      </Section>

      <Section title="Never automatic" help="Actions Claude is told never to take on its own when it commits. You do them yourself.">
        <div className="choices row">
          {HOLD.map((h) => {
            const on = form.hold.includes(h.value);
            return (
              <label key={h.value} className={`choice ${on ? "on" : ""}`}>
                <input type="checkbox" checked={on}
                  onChange={() => edit({ hold: on ? form.hold.filter((x) => x !== h.value) : [...form.hold, h.value] })} />
                <span><strong>{h.value}</strong><span className="muted small">{h.help}</span></span>
              </label>
            );
          })}
        </div>
      </Section>

      <Section title="Commit prompt" help="The message bc sends to make Claude commit after approval.">
        <Choice name="commit" value={customCommit ? "custom" : "default"} onChange={(v) => { setCustomCommit(v === "custom"); save.setStatus(null); }} options={[
          { value: "default", label: "Default", help: <>The shared <code>workflow.commit</code> prompt (Settings › Prompts), which lists the actions above.</> },
          { value: "custom", label: "Custom for this project", help: "Your own text, used as is." },
        ]} />
        {customCommit && (
          <textarea className="code" rows={5} value={form.commit_prompt} aria-label="Custom commit prompt"
            placeholder="Commit the changes with a Conventional Commits message. Do not push."
            onChange={(e) => edit({ commit_prompt: e.target.value })} />
        )}
      </Section>

      <Section title="Read guard" help="Stops Claude from reading a whole big file at once (without offset/limit), which fills its context. It is asked to read the part it needs instead.">
        <label className="toggle">
          <input type="checkbox" checked={form.read_guard.enabled}
            onChange={(e) => edit({ read_guard: { ...form.read_guard, enabled: e.target.checked } })} />
          <span>Block unbounded reads of big files</span>
        </label>
        {form.read_guard.enabled && (
          <label className="field inline">
            <input type="number" min={0} step={50} value={form.read_guard.min_lines}
              onChange={(e) => edit({ read_guard: { ...form.read_guard, min_lines: Math.max(0, Number(e.target.value)) } })} />
            <span>lines or more count as big (default {def.read_guard.min_lines})</span>
          </label>
        )}
      </Section>

      <Section title="Compact context" help="While a session's review, tests or other steps run, the session is idle: bc can send /compact then, so fix rounds and later prompts start with a lighter context.">
        <label className="toggle">
          <input type="checkbox" checked={!!form.compact?.after_steps}
            onChange={(e) => edit({ compact: { threshold: form.compact?.threshold ?? 50, after_steps: e.target.checked } })} />
          <span>Always compact when the steps start</span>
        </label>
        {!form.compact?.after_steps && (
          <label className="field inline">
            <input type="number" min={0} max={100} step={5} value={form.compact?.threshold ?? 50}
              onChange={(e) => edit({ compact: { after_steps: false, threshold: Math.min(100, Math.max(0, Number(e.target.value))) } })} />
            <span>% of context used or more triggers it (0 = never, default {def.compact?.threshold ?? 50})</span>
          </label>
        )}
      </Section>

      <div className="set-actions">
        <button className="btn primary" disabled={!dirty || save.busy} onClick={submit}>Save</button>
        {dirty && (
          <button className="btn ghost" onClick={() => { setForm(project.config); setCustomCommit(project.config.commit_prompt !== ""); }}>
            Discard changes
          </button>
        )}
        {project.stored && (
          <button className={`btn danger-ghost ${armed ? "armed" : ""}`} disabled={save.busy} onClick={reset}>
            {armed ? "Click again to reset" : "Reset to defaults"}
          </button>
        )}
        <StatusLine status={save.status} />
      </div>
      <p className="muted small">Stored in <code>{project.path}</code>, outside the repository.</p>
    </section>
  );
}
