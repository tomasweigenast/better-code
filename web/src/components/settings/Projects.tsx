import { useEffect, useState } from "react";
import { settings } from "../../api";
import { useBackends } from "../AgentPicker";
import { CompactPicker } from "../CompactPicker";
import { PipelineEditor } from "../PipelineEditor";
import type { ProjectConfig, ProjectSettings } from "../../types";
import {
  Badge, Button, Card, Checkbox, Field, Input, OrderedChecklist, RadioGroup, Section, Select, StatusLine, Switch, Textarea, useLoad, useSave, EmptyState,
} from "../../ui";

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
  if (error) return <EmptyState tone="error" compact title="Could not load the projects" description={error} />;
  if (!data) return <p className="muted settings-loading" role="status">Loading…</p>;
  if (!cur) {
    return (
      <EmptyState compact title="No projects yet"
        description={<>A project shows up here after its first <code>bc run</code>, <code>bc config</code> or plan.</>} />
    );
  }
  return (
    <div className="settings-cards">
      <Card>
        <Field label="Project">
          {({ id }) => (
            <Select id={id} block value={cur.root} onChange={setRoot}
              options={list.map((p) => ({ value: p.root, label: `${p.name} (${p.root})`, title: p.root }))} />
          )}
        </Field>
        <p className="muted small project-status">
          {cur.stored ? <Badge tone="accent">Customized</Badge> : <Badge tone="neutral">Using defaults</Badge>}
          <span>What bc does after every turn Claude finishes in this project.</span>
        </p>
      </Card>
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
    <>
      <Card title="Checks after each turn">
        <Section title="Steps"
          help={<>Agents that check Claude's work every time it finishes a turn. Steps in the same row run at the same time; rows run
            one after the other. Click a step to choose its backend, model and effort. Default: {def.steps.map((g) => g.map((s) => s.name).join(" + ")).join(", then ") || "none"}.</>}>
          <PipelineEditor groups={form.steps} onChange={(steps) => edit({ steps })} backends={backends}
            empty="No checks: the turn goes straight to approval." />
        </Section>
      </Card>

      <Card title="Approval">
        <Section title="When the checks finish" help="Whether bc waits for you before running the steps after approval.">
          <RadioGroup aria-label="When the checks finish" value={form.on_done as "ask" | "auto"} onChange={(on_done) => edit({ on_done })} options={[
            { value: "ask", label: "Wait for my OK", help: <>Approve or reject from the dashboard, Telegram or <code>bc workflow approve</code>.</> },
            { value: "auto", label: "Approve automatically", help: "Moves on by itself when the checks leave no RISK findings or failing tests." },
          ]} />
        </Section>

        <Section title="Fix rounds" help="How many times findings or failing tests go back to Claude for a fix before the result is handed to you.">
          <Field label="Rounds" inline>
            {({ id, describedBy }) => (
              <div className="input-suffix">
                <Input id={id} aria-describedby={describedBy} type="number" min={0} max={10} value={form.max_review_rounds} className="w-compact"
                  onChange={(e) => edit({ max_review_rounds: Math.max(0, Number(e.target.value)) })} />
                <span className="muted small">
                  {form.max_review_rounds === 0 ? "Never: you decide right away" : `Up to ${form.max_review_rounds} round${form.max_review_rounds === 1 ? "" : "s"}`} (default {def.max_review_rounds})
                </span>
              </div>
            )}
          </Field>
        </Section>

        <Section title="After approval" help="What happens once the turn is approved. Checked steps run in the order shown; use the arrows to change it.">
          <OrderedChecklist value={form.after_approval} onChange={(after_approval) => edit({ after_approval })} options={AFTER_APPROVAL} />
        </Section>

        <Section title="Never automatic" help="Actions Claude is told never to take on its own when it commits. You do them yourself.">
          <div className="choice-grid">
            {HOLD.map((h) => {
              const on = form.hold.includes(h.value);
              return (
                <div key={h.value} className={`choice ${on ? "on" : ""}`}>
                  <Checkbox checked={on} label={<code>{h.value}</code>} description={h.help}
                    onCheckedChange={() => edit({ hold: on ? form.hold.filter((x) => x !== h.value) : [...form.hold, h.value] })} />
                </div>
              );
            })}
          </div>
        </Section>
      </Card>

      <Card title="Commit and reading">
        <Section title="Commit prompt" help="The message bc sends to make Claude commit after approval.">
          <RadioGroup aria-label="Commit prompt" value={customCommit ? "custom" : "default"}
            onChange={(v) => { setCustomCommit(v === "custom"); save.setStatus(null); }} options={[
              { value: "default", label: "Default", help: <>The shared <code>workflow.commit</code> prompt (Settings › Prompts), which lists the actions above.</> },
              { value: "custom", label: "Custom for this project", help: "Your own text, used as is." },
            ]} />
          {customCommit && (
            <Field label="Custom commit prompt">
              {({ id }) => (
                <Textarea id={id} mono className="code-area" rows={5} value={form.commit_prompt}
                  placeholder="Commit the changes with a Conventional Commits message. Do not push."
                  onChange={(e) => edit({ commit_prompt: e.target.value })} />
              )}
            </Field>
          )}
        </Section>

        <Section title="Read guard" help="Stops Claude from reading a whole big file at once (without offset/limit), which fills its context. It is asked to read the part it needs instead.">
          <Switch checked={form.read_guard.enabled} label="Block unbounded reads of big files"
            onCheckedChange={(v) => edit({ read_guard: { ...form.read_guard, enabled: v } })} />
          {form.read_guard.enabled && (
            <Field label="Big file starts at" inline>
              {({ id, describedBy }) => (
                <div className="input-suffix">
                  <Input id={id} aria-describedby={describedBy} type="number" min={0} step={50} value={form.read_guard.min_lines} className="w-compact"
                    onChange={(e) => edit({ read_guard: { ...form.read_guard, min_lines: Math.max(0, Number(e.target.value)) } })} />
                  <span className="muted small">lines (default {def.read_guard.min_lines})</span>
                </div>
              )}
            </Field>
          )}
        </Section>

        <Section title="Compact context" help="When a turn ends and its review, tests or other steps start, the session is idle: bc can send /compact then, so fix rounds start with a lighter context. Plans use this unless they set their own.">
          <CompactPicker value={form.compact ?? { after_steps: false, threshold: def.compact?.threshold ?? 50 }}
            onChange={(c) => c && edit({ compact: c })} />
        </Section>
      </Card>

      <div className="savebar">
        <Button variant="primary" disabled={!dirty} busy={save.busy} onClick={submit}>Save changes</Button>
        {dirty && (
          <Button variant="ghost" onClick={() => { setForm(project.config); setCustomCommit(project.config.commit_prompt !== ""); }}>
            Discard changes
          </Button>
        )}
        {project.stored && (
          <Button variant="danger-ghost" disabled={save.busy} onClick={reset} className={armed ? "armed" : undefined}>
            {armed ? "Click again to reset" : "Reset to defaults"}
          </Button>
        )}
        <StatusLine status={save.status} />
      </div>
      <p className="muted small">Stored in <code>{project.path}</code>, outside the repository.</p>
    </>
  );
}
