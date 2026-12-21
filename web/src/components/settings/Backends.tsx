import { useEffect, useState, type ReactNode } from "react";
import { X } from "lucide-react";
import { settings } from "../../api";
import { ACPPolicyPicker } from "../PipelineEditor";
import type { BackendEntry, BackendsSettings, ExecSpec } from "../../types";
import { ChipList, KeyValueRows, OrderedChecklist, Section, StatusLine, useLoad, useSave } from "./controls";
import { Badge, Button, Card, EmptyState, Field, IconButton, Input, RadioGroup, Select, type SelectOption } from "../../ui";

const PRESET_HELP: Record<string, string> = {
  opencode: "opencode run: any model opencode supports (DeepSeek, GPT, Gemini…).",
  "cmd-acp": "Command Code via ACP, with scoped approvals for tests.",
  cmd: "A Claude Code compatible CLI run in print mode, with model and effort.",
  codex: "OpenAI Codex CLI (codex exec), answer read from its JSON event stream.",
  gemini: "Google Gemini CLI with JSON output; falls back to claude if it fails.",
};

const PLACEHOLDERS = [
  { value: "{prompt}", help: "The full prompt (role instructions + brief). Needed when the prompt is sent as an argument." },
  { value: "{model}", help: "The model the step asks for, translated by the aliases below (or the default model)." },
  { value: "{effort}", help: "The reasoning effort for this backend. Using it enables the Effort picker." },
  { value: "{dir}", help: "The directory the agent works in." },
];

const EMPTY: ExecSpec = { command: "", args: [], env: {}, response: {} };

// clean drops empty optional fields so the stored file stays small.
function clean(s: ExecSpec): ExecSpec {
  const out: ExecSpec = { command: s.command.trim(), env: {}, response: {} };
  if (s.transport === "acp") {
    out.transport = s.transport;
    if (s.acp_policy) out.acp_policy = s.acp_policy;
    if (s.acp_allow_commands?.length) out.acp_allow_commands = s.acp_allow_commands;
  }
  if (s.args?.length) out.args = s.args;
  if (s.edit_args?.length) out.edit_args = s.edit_args;
  if (s.run_args?.length) out.run_args = s.run_args;
  if (s.input && s.input !== "stdin") out.input = s.input;
  if (s.model?.trim()) out.model = s.model.trim();
  if (s.models && Object.keys(s.models).length) out.models = s.models;
  if (s.transport === "acp" || s.args?.some((arg) => arg.includes("{effort}"))) {
    if (s.efforts?.length) out.efforts = s.efforts;
    if (s.default_effort) out.default_effort = s.default_effort;
  }
  if (s.timeout) out.timeout = s.timeout;
  if (s.env.inherit?.length) out.env.inherit = s.env.inherit;
  if (s.env.values && Object.keys(s.env.values).length) out.env.values = s.env.values;
  const fmt = s.response.format ?? "text";
  if (fmt !== "text") {
    out.response = { format: fmt, pointer: s.response.pointer?.trim() };
    if (fmt === "jsonl") {
      if (s.response.match && Object.keys(s.response.match).length) out.response.match = s.response.match;
      if (s.response.take === "concat") out.response.take = "concat";
    }
  }
  if (s.fallback?.length) out.fallback = s.fallback;
  return out;
}

function toMap(list: BackendEntry[]): Record<string, ExecSpec> {
  return Object.fromEntries(list.map((b) => [b.name, b.spec]));
}

function uniqueName(taken: string[], base: string) {
  if (!taken.includes(base)) return base;
  for (let i = 2; ; i++) if (!taken.includes(`${base}-${i}`)) return `${base}-${i}`;
}

type Draft = { original: string | null; name: string; spec: ExecSpec; installed?: boolean };

export function Backends() {
  const projects = useLoad(settings.projects);
  const [scope, setScope] = useState("");
  const { data, error, reload } = useLoad(() => settings.backends(scope), [scope]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [armed, setArmed] = useState<string | null>(null);
  const save = useSave();
  useEffect(() => { setDraft(null); setArmed(null); save.setStatus(null); /* eslint-disable-next-line react-hooks/exhaustive-deps */ }, [scope]);

  const scopeSelect = (
    <Card title="Scope">
      <p className="muted small">
        The CLIs bc can run agents on: review and test checks, custom steps, <code>bc delegate</code> and headless plan stages.
        Each step picks one in its Backend field. <strong>claude</strong> (<code>claude -p</code>) is built in and always available.
      </p>
      <Field label="Applies to" hint={scope === ""
        ? "Backends defined here are available in every project."
        : "Backends defined here exist only in this project. One with the same name as a backend for all projects replaces it here."}>
        {({ id }) => (
          <Select id={id} block value={scope} onChange={setScope} options={[
            { value: "", label: "All projects" },
            ...(projects.data?.projects ?? []).map((p): SelectOption => ({ value: p.root, label: `Only ${p.name} (${p.root})`, title: p.root })),
          ]} />
        )}
      </Field>
    </Card>
  );

  if (error) return <div className="settings-cards">{scopeSelect}<EmptyState tone="error" compact title="Could not load the backends" description={error} /></div>;
  if (!data) return <div className="settings-cards">{scopeSelect}<p className="muted settings-loading" role="status">Loading…</p></div>;

  const mine = toMap(data.backends);
  const taken = [...Object.keys(mine), "claude"];
  const persist = (next: Record<string, ExecSpec>, done: string) =>
    save.run(async () => { await settings.saveBackends(scope, next); await reload(); setDraft(null); }, done);
  const remove = (name: string) => {
    if (armed !== name) { setArmed(name); return; }
    setArmed(null);
    const next = { ...mine };
    delete next[name];
    persist(next, `Removed ${name}`);
  };
  const addFrom = (key: string) => {
    if (!key) return;
    const preset = data.presets.find((p) => p.name === key);
    setDraft({ original: null, name: uniqueName(taken, preset ? preset.name : "my-cli"), spec: preset ? structuredClone(preset.spec) : structuredClone(EMPTY) });
    save.setStatus(null);
  };
  const overridden = new Set(data.backends.map((b) => b.name));

  return (
    <div className="settings-cards">
      {scopeSelect}
      <Card title="Backends" actions={<Badge tone="neutral">{data.backends.length + data.inherited.filter((b) => !overridden.has(b.name)).length + 1}</Badge>}>
        <ul className="backend-list">
          <li className="backend-item">
            <div>
              <strong>claude</strong> <span className="badge neutral">built in</span>
              <p className="muted small">Claude Code in print mode (<code>claude -p</code>). Models opus, sonnet, haiku; every effort level.</p>
            </div>
          </li>
          {data.backends.map((b) => (
            <BackendRow key={b.name} entry={b} badge={data.inherited.some((x) => x.name === b.name) ? "overrides the shared one" : undefined}>
              <Button size="sm" onClick={() => { setDraft({ original: b.name, name: b.name, spec: structuredClone(b.spec), installed: b.installed }); save.setStatus(null); }}>Edit</Button>
              <Button size="sm" variant="ghost" onClick={() => setDraft({ original: null, name: uniqueName(taken, b.name), spec: structuredClone(b.spec) })}>Duplicate</Button>
              <Button size="sm" variant="danger-ghost" disabled={save.busy} onClick={() => remove(b.name)}>
                {armed === b.name ? "Click again to remove" : "Remove"}
              </Button>
            </BackendRow>
          ))}
          {data.inherited.filter((b) => !overridden.has(b.name)).map((b) => (
            <BackendRow key={`inh-${b.name}`} entry={b} badge="from all projects">
              <Button size="sm" onClick={() => setDraft({ original: null, name: b.name, spec: structuredClone(b.spec), installed: b.installed })}
                title="Define a version of this backend used only in this project">Override here</Button>
            </BackendRow>
          ))}
        </ul>
        {data.backends.length === 0 && (
          <p className="muted small">{scope === "" ? "No extra backends yet: every step runs on claude." : "No backends specific to this project."}</p>
        )}
        <div className="savebar">
          <Select value="" onChange={addFrom} aria-label="Add a backend" placeholder="+ Add a backend…"
            options={[
              ...data.presets.map((p): SelectOption => ({ value: p.name, label: p.name, title: PRESET_HELP[p.name] ? `${p.name} — ${PRESET_HELP[p.name]}` : p.name })),
              { value: "blank", label: "Blank — start from an empty command" },
            ]} />
          {!draft && <StatusLine status={save.status} />}
        </div>
        <p className="muted small">Stored in <code>{data.path}</code>.</p>
      </Card>
      {draft && (
        <BackendForm key={`${draft.original ?? ""}:${draft.name}`} draft={draft} data={data} taken={taken} busy={save.busy}
          status={save.status} onCancel={() => { setDraft(null); save.setStatus(null); }}
          onSave={(name, spec) => {
            const next = { ...mine };
            if (draft.original) delete next[draft.original];
            next[name] = clean(spec);
            persist(next, `Saved ${name}`);
          }} />
      )}
    </div>
  );
}

function BackendRow({ entry, badge, children }: { entry: BackendEntry; badge?: string; children: ReactNode }) {
  const s = entry.spec;
  return (
    <li className="backend-item">
      <div>
        <strong>{entry.name}</strong>{" "}
        {badge && <span className="badge neutral">{badge}</span>}{" "}
        {!entry.installed && <span className="badge warn" title="The daemon cannot find this command in its PATH">command not found</span>}
        <p className="muted small mono">{[s.command, ...(s.args ?? [])].join(" ")}</p>
        <p className="muted small">
          {s.model ? <>Default model {s.model}. </> : null}
          {s.fallback?.length ? <>Falls back to {s.fallback.join(", ")}. </> : null}
          {s.timeout ? <>Time limit {s.timeout}.</> : null}
        </p>
      </div>
      <div className="backend-acts">{children}</div>
    </li>
  );
}

// preview expands the args like the daemon does, with sample values.
function preview(s: ExecSpec): string {
  const sample: Record<string, string> = { "{model}": s.model || "", "{effort}": s.default_effort || s.efforts?.[0] || "high", "{dir}": "/path/to/repo", "{prompt}": "<prompt>" };
  const out: string[] = [];
  for (const a of s.args ?? []) {
    const v = a.replace(/\{model\}|\{effort\}|\{dir\}|\{prompt\}/g, (m) => sample[m]);
    if (v === "" && a !== "") {
      if (out.length && out[out.length - 1].startsWith("-")) out.pop();
      continue;
    }
    out.push(/\s/.test(v) || v === "" ? JSON.stringify(v) : v);
  }
  return [s.command || "<command>", ...out].join(" ");
}

function parseTimeout(t?: string): { n: number; unit: string } | null {
  if (!t) return null;
  const m = /^(\d+)(s|m|h)$/.exec(t);
  return m ? { n: Number(m[1]), unit: m[2] } : { n: 30, unit: "m" };
}

function BackendForm({ draft, data, taken, busy, status, onCancel, onSave }: {
  draft: Draft; data: BackendsSettings; taken: string[]; busy: boolean; status: ReturnType<typeof useSave>["status"];
  onCancel: () => void; onSave: (name: string, spec: ExecSpec) => void;
}) {
  const [name, setName] = useState(draft.name);
  const [s, setS] = useState<ExecSpec>({ ...EMPTY, ...draft.spec, env: draft.spec.env ?? {}, response: draft.spec.response ?? {} });
  const [onlyEnv, setOnlyEnv] = useState(!!draft.spec.env?.inherit?.length);
  const edit = (p: Partial<ExecSpec>) => setS({ ...s, ...p });
  const prompts = (s.args ?? []).reduce((n, a) => n + (a.match(/\{prompt\}/g)?.length ?? 0), 0);
  const fmt = s.response.format || "text";
  const timeout = parseTimeout(s.timeout);
  const others = ["claude", ...new Set([...Object.keys(toMap(data.backends)), ...data.inherited.map((b) => b.name)])]
    .filter((n) => n !== name && n !== draft.original);

  const problems: string[] = [];
  if (!/^[a-z0-9][a-z0-9_-]{0,30}$/.test(name)) problems.push("Name: 1-31 lowercase letters, digits, '-' or '_'.");
  else if (name === "claude") problems.push("claude is the built-in backend; pick another name.");
  else if (name !== draft.original && taken.includes(name)) problems.push(`There is already a backend called ${name} here.`);
  if (!s.command.trim()) problems.push("Command is required.");
  if (s.input === "argument" && prompts !== 1) problems.push("When the prompt is sent as an argument, exactly one argument must contain {prompt}.");
  if (fmt !== "text" && !s.response.pointer?.trim()) problems.push("Say where the answer is (JSON pointer).");

  const usesEffort = s.transport === "acp" || (s.args ?? []).some((arg) => arg.includes("{effort}"));
  const efforts = s.efforts ?? [];
  if (!usesEffort && efforts.length) problems.push("Effort levels require {effort} in Arguments.");
  if (s.default_effort && !efforts.includes(s.default_effort)) problems.push("Choose a default from the configured effort levels.");

  return (
    <Card className="backend-form" aria-label={`Backend ${name}`}
      title={draft.original ? `Edit ${draft.original}` : "New backend"}
      actions={<IconButton label="Close" icon={<X size={16} aria-hidden />} onClick={onCancel} />}>
      <Section title="Name and command" help="The name is what steps pick in their Backend field. The command is the program bc runs, found in the daemon's PATH.">
        <div className="form-grid">
          <Field label="Name">
            {({ id, describedBy, invalid }) => (
              <Input id={id} aria-describedby={describedBy} value={name} spellCheck={false} mono invalid={invalid}
                onChange={(e) => setName(e.target.value.toLowerCase())} />
            )}
          </Field>
          <Field label="Command">
            {({ id, describedBy }) => (
              <Input id={id} aria-describedby={describedBy} value={s.command} spellCheck={false} mono placeholder="opencode"
                onChange={(e) => edit({ command: e.target.value })} />
            )}
          </Field>
        </div>
        <Field label="Transport">
          {({ id }) => (
            <Select id={id} block value={s.transport ?? ""} onChange={(v) => edit(v === "acp"
              ? { transport: "acp", args: ["acp"], input: "", edit_args: [], run_args: [], response: {} }
              : { transport: undefined, args: [] })}
              options={[{ value: "", label: "Process output" }, { value: "acp", label: "Agent Client Protocol" }]} />
          )}
        </Field>
        {draft.installed === false && s.command === draft.spec.command && (
          <p className="note" role="status">The daemon cannot find <code>{s.command}</code> in its PATH. Install it or use a full path.</p>
        )}
      </Section>

      <Section title="Arguments" help={<>Passed to the command in this order. Insert placeholders with the buttons; an argument that ends up empty
        (for example <code>{"{model}"}</code> when no model is set) is dropped together with the flag right before it.</>}>
        <ChipList label="Arguments" value={s.args ?? []} onChange={(args) => edit({ args })} placeholder="--flag or value" inserts={PLACEHOLDERS} />
        <p className="preview"><span className="muted small">Runs as</span> <code>{preview(s)}</code>{s.transport !== "acp" && s.input !== "argument" && <span className="muted small"> &lt; prompt on stdin</span>}</p>
      </Section>

      {s.transport === "acp" && (
        <Section title="ACP permissions" help="Automatic approvals apply to Go test files in the worktree and exact commands listed here.">
          <ACPPolicyPicker value={s.acp_policy} inherited="Default (automatic)" onChange={(acp_policy) => edit({ acp_policy })} />
          <ChipList label="Allowed commands" value={s.acp_allow_commands ?? []}
            onChange={(acp_allow_commands) => edit({ acp_allow_commands })} placeholder="go test ./..." />
        </Section>
      )}
      {s.transport !== "acp" && <>
      <Section title="Extra arguments when the agent may edit files" help="Added at the end for roles that change code (tests, custom steps with “Can edit files”, plan stages). Usually the CLI's auto-approve flag.">
        <ChipList label="Edit arguments" value={s.edit_args ?? []} onChange={(edit_args) => edit({ edit_args })} placeholder="--auto" />
        <ChipList label="Run arguments" value={s.run_args ?? []} onChange={(run_args) => edit({ run_args })} placeholder="--yolo" />
      </Section>

      <Section title="How the prompt is sent" help="Where the CLI expects the instructions.">
        <RadioGroup aria-label="How the prompt is sent" value={(s.input || "stdin") as "stdin" | "argument"} onChange={(input) => edit({ input })} options={[
          { value: "stdin", label: "Standard input", help: "The prompt is piped into the command." },
          { value: "argument", label: "As an argument", help: <>The prompt replaces <code>{"{prompt}"}</code> in the arguments.</> },
        ]} />
        {s.input === "argument" && prompts === 0 && (
          <div><Button size="sm" onClick={() => edit({ args: [...(s.args ?? []), "{prompt}"] })}>Add {"{prompt}"} as the last argument</Button></div>
        )}
      </Section>
      </>}

      <Section title="Models" help={<>The default model is used when a step does not choose one. Aliases translate the names steps pick
        (like <code>opus</code>) into this CLI's model ids; they also fill the Model list in the step pickers.</>}>
        <Field label="Default model (optional)">
          {({ id, describedBy }) => (
            <Input id={id} aria-describedby={describedBy} value={s.model ?? ""} spellCheck={false} mono placeholder="provider/model-id" onChange={(e) => edit({ model: e.target.value })} />
          )}
        </Field>
        <KeyValueRows value={s.models ?? {}} onChange={(models) => edit({ models })} keyLabel="Alias" valueLabel="Model id"
          keyPlaceholder="opus" valuePlaceholder="anthropic/claude-opus-5-5" />
      </Section>

      {(usesEffort || efforts.length > 0) && (
        <Section title="Reasoning effort" help="Use the values accepted by this CLI. Leave the list empty to keep the existing effort options.">
          <ChipList label="Effort levels" value={efforts}
            onChange={(values) => edit({ efforts: values, default_effort: values.includes(s.default_effort ?? "") ? s.default_effort : "" })}
            placeholder="Effort level" />
          <Field label="Default effort">
            {({ id }) => (
              <Select id={id} block value={s.default_effort ?? ""} onChange={(v) => edit({ default_effort: v })}
                options={[{ value: "", label: "Use role default when supported" }, ...efforts.map((effort) => ({ value: effort, label: effort }))]} />
            )}
          </Field>
        </Section>
      )}

      <Section title="Time limit" help="The run is stopped if it takes longer.">
        <RadioGroup aria-label="Time limit" value={timeout ? "limit" : "none"} onChange={(v) => edit({ timeout: v === "none" ? "" : "30m" })} layout="grid" options={[
          { value: "none", label: "No limit" },
          { value: "limit", label: "Stop after" },
        ]} />
        {timeout && (
          <div className="input-suffix">
            <Field label="Amount">
              {({ id }) => (
                <Input id={id} type="number" min={1} value={timeout.n} className="w-compact"
                  onChange={(e) => edit({ timeout: `${Math.max(1, Number(e.target.value))}${timeout.unit}` })} />
              )}
            </Field>
            <Field label="Unit">
              {({ id }) => (
                <Select id={id} value={timeout.unit} onChange={(u) => edit({ timeout: `${timeout.n}${u}` })} options={[
                  { value: "s", label: "seconds" }, { value: "m", label: "minutes" }, { value: "h", label: "hours" },
                ]} />
              )}
            </Field>
          </div>
        )}
      </Section>

      <Section title="Environment" help="The variables the command sees. bc always adds BC_DELEGATED=1 and NO_COLOR=1.">
        <RadioGroup aria-label="Environment" value={onlyEnv ? "only" : "all"} layout="grid"
          onChange={(v) => { setOnlyEnv(v === "only"); if (v === "all") edit({ env: { ...s.env, inherit: [] } }); }} options={[
            { value: "all", label: "Inherit everything", help: "The daemon's whole environment (API keys included)." },
            { value: "only", label: "Only these variables", help: "Safer: the command only gets the variables you list." },
          ]} />
        {onlyEnv && (
          <ChipList label="Inherited variables" value={s.env.inherit ?? []} onChange={(inherit) => edit({ env: { ...s.env, inherit } })}
            placeholder="PATH" inserts={["PATH", "HOME"].filter((x) => !(s.env.inherit ?? []).includes(x)).map((x) => ({ value: x, help: `Pass ${x} through` }))} />
        )}
        <p className="muted small">Fixed values, set on top:</p>
        <KeyValueRows value={s.env.values ?? {}} onChange={(values) => edit({ env: { ...s.env, values } })} keyLabel="Variable" valueLabel="Value"
          keyPlaceholder="OPENAI_BASE_URL" />
      </Section>

      {s.transport !== "acp" && <Section title="Reading the answer" help="How bc finds the agent's reply in what the command prints.">
        <RadioGroup aria-label="Reading the answer" value={fmt as "text" | "json" | "jsonl"} onChange={(format) => edit({ response: { ...s.response, format } })} options={[
          { value: "text", label: "Plain text", help: "Everything printed is the answer." },
          { value: "json", label: "One JSON document", help: "The answer is a field inside it." },
          { value: "jsonl", label: "JSON lines (event stream)", help: "One JSON object per line; the answer comes from the matching lines." },
        ]} />
        {fmt !== "text" && (
          <Field label="Where the answer is (JSON pointer)">
            {({ id, describedBy }) => (
              <Input id={id} aria-describedby={describedBy} value={s.response.pointer ?? ""} spellCheck={false} mono placeholder={fmt === "json" ? "/response" : "/item/text"}
                onChange={(e) => edit({ response: { ...s.response, pointer: e.target.value } })} />
            )}
          </Field>
        )}
        {fmt === "jsonl" && (
          <>
            <p className="muted small">Only use lines where (pointer = value):</p>
            <KeyValueRows value={s.response.match ?? {}} onChange={(match) => edit({ response: { ...s.response, match } })}
              keyLabel="Pointer" valueLabel="Equals" keyPlaceholder="/type" valuePlaceholder="item.completed" />
            <RadioGroup aria-label="Which matching lines" value={(s.response.take || "last") as "last" | "concat"} onChange={(take) => edit({ response: { ...s.response, take } })} options={[
              { value: "last", label: "Last matching line", help: "For CLIs that print the final message at the end." },
              { value: "concat", label: "Join all matching lines", help: "For CLIs that stream the answer in pieces." },
            ]} />
          </>
        )}
      </Section>}

      <Section title="Fallback" help="If this backend fails (not installed, error, time limit), these are tried next, in the order shown.">
        <OrderedChecklist value={s.fallback ?? []} onChange={(fallback) => edit({ fallback })}
          options={others.map((o) => ({ value: o, label: o }))} />
      </Section>

      {problems.length > 0 && <ul className="problems" role="alert">{problems.map((p) => <li key={p} className="error">{p}</li>)}</ul>}
      <div className="savebar">
        <Button variant="primary" busy={busy} disabled={problems.length > 0} onClick={() => onSave(name, s)}>Save backend</Button>
        <Button variant="ghost" onClick={onCancel}>Cancel</Button>
        <StatusLine status={status} />
      </div>
    </Card>
  );
}
