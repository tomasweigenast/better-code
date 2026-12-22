// Dev-only fixture data for the dashboard (BC_FIXTURES=1). Nothing here is
// imported by the app; the Vite middleware in server.ts serves it.
import type {
  Agent, BackendsSettings, GlobalSettings, LiveSession, PlanView, Project, ProjectSettings,
  PromptSetting, Question, Snapshot, StageView, TelegramSettings, FinishStep,
} from "../../src/types";

// The memory-* scenarios are the default project with project memory in another state (see memory.ts).
export const SCENARIOS = ["default", "big-plan", "user-plan", "real-plan", "running", "attention", "empty", "error", "memory-off", "memory-empty", "memory-down"] as const;
export type Scenario = (typeof SCENARIOS)[number];

const T0 = Date.now();
const ago = (min: number) => new Date(T0 - min * 60_000).toISOString();

const CFG = {
  dashboard: { enabled: true, port: 7777, bind: "127.0.0.1" },
  stuck_minutes: 10,
  agent_idle_minutes: 0,
  on_agent_stall: "ask" as const,
  telemetry: true,
  memory: { enabled: true, extract: true, llm_recall: true, backend: "claude", model: "haiku" },
};

const live = (state: LiveSession["state"], extra: Partial<LiveSession> = {}): LiveSession => ({
  state, activity: state === "working" ? "Edit" : undefined, activity_since: ago(1),
  context: 42, cost: 1.23, model: "sonnet", last_event_at: ago(0), ...extra,
});

const ROOT_A = "/work/better-code";
const ROOT_B = "/work/billing-api";
const ROOT_C = "/work/design-system";

function stage(id: string, title: string, status: string, depends: string[] = [], extra: Partial<StageView> = {}): StageView {
  return {
    id, title, kind: "stage", executor: "session", status, depends_on: depends, checks: ["review", "tests"],
    max_rounds: 2, attempts: 1, ...extra,
  };
}

function agentFor(st: StageView, plan: string, extra: Partial<Agent> = {}): Agent {
  const running = st.status === "running";
  return {
    id: `${plan}-${st.id}`, kind: "stage", dir: ROOT_A, started: ago(running ? 14 : 90), running,
    exit: running ? 0 : 0, output: running ? 48_000 : 9_000, plan, stage: st.id, status: st.status,
    title: st.title, backend: "claude", model: "sonnet", effort: "medium", role: "executor",
    live: running ? live("working") : undefined, ...extra,
  };
}

function finishDefault(): FinishStep[] {
  return [
    { name: "handoff", status: "pending" },
    { name: "merge", status: "pending", merged: {} },
    { name: "tests", status: "pending" },
  ];
}

function plan(p: Partial<PlanView> & Pick<PlanView, "id" | "stages">): PlanView {
  return {
    created: ago(240), started: true, complete: false, active: true, summary: "", base: "main",
    max_parallel: 3, pending_checks: {}, finish_cfg: ["handoff", "merge", "tests"], finish: finishDefault(),
    finished: false, ...p,
  };
}

// Small plan: three stages, one running.
function smallPlan(): PlanView {
  const stages = [
    stage("schema", "Schema", "done"),
    stage("api", "Endpoints", "done", ["schema"]),
    stage("ui", "Settings screen", "running", ["api"]),
  ];
  return plan({
    id: "rate-limits", title: "Rate limits per key", description: "Limit requests per API key with a sliding window, and show the state in settings.",
    stages, summary: "2 of 3 stages done", finish: finishDefault(),
  });
}

// withRuns gives the stages of a plan realistic run data: a session, start and
// end times, and the commits of the finished stages ("sha subject", as the daemon sends them).
function withRuns(planId: string, stages: StageView[]): StageView[] {
  return stages.map((s, i) => {
    const filled = { ...s, executor: "session", backend: "claude", model: s.model ?? "sonnet", effort: s.effort ?? "medium" };
    if (s.status === "pending") return filled;
    const done = s.status === "done";
    return {
      ...filled,
      session: `${planId}-${s.id}`,
      started: ago(90 - i * 4),
      ended: done || s.status === "failed" ? ago(20 - i) : undefined,
      commits: done ? [`${(i + 1).toString(16)}a4e9c feat(units): ${(s.title ?? s.id).toLowerCase()}`] : undefined,
    };
  });
}

// checkRuns are the delegated checks each stage ran, as children of its session:
// finished stages ran review once and tests twice (fail, then pass); the failed
// one stopped at its failing tests; the running one is in review.
function checkRuns(planId: string, stages: StageView[]): Agent[] {
  void planId;
  const out: Agent[] = [];
  const run = (st: StageView, id: string, role: string, at: number, len: number, ok: boolean, running = false): Agent => ({
    id, kind: "delegate", dir: ROOT_B, started: ago(at), ended: running ? undefined : ago(at - len), running,
    exit: ok || running ? 0 : 1, output: 2_000, parent: st.session, role, name: role, title: role,
    backend: "claude", model: role === "tests" ? "haiku" : "opus", status: running ? "running" : ok ? "done" : "failed",
    verdict: running ? undefined : ok ? "ok" : "fail", error: ok || running ? undefined : "exit 1: tests failed",
  }) as Agent;
  stages.forEach((st, i) => {
    if (!st.session) return;
    const base = 90 - i * 4;
    if (st.status === "done") {
      out.push(run(st, `${st.session}-review`, "review", base - 10, 2, true));
      out.push(run(st, `${st.session}-tests-1`, "tests", base - 14, 3, false));
      out.push(run(st, `${st.session}-tests-2`, "tests", base - 18, 3, true));
    } else if (st.status === "failed") {
      out.push(run(st, `${st.session}-tests-1`, "tests", base - 12, 3, false));
    } else if (st.status === "running") {
      out.push(run(st, `${st.session}-review`, "review", 3, 0, true, true));
    }
  });
  return out;
}

// realPlan is the E2E plan rp-3: every stage runs implement, review, tests and a
// custom step (lint-docs), then commit; two stages wait for approval and one
// stage runs its implement step. Long names test the chip and action layout.
function realPlan(): { plan: PlanView; agents: Agent[] } {
  const checks = ["implement", "review", "tests", "lint-docs"];
  const awaiting = { phase: "awaiting_approval" };
  const stages: StageView[] = [
    stage("a1", "A1", "done", [], { checks }),
    stage("a2", "A2", "done", [], { checks }),
    stage("b1", "B1", "done", ["a1", "a2"], { checks }),
    stage("c1", "C1", "running", ["b1"], { checks, ...awaiting }),
    stage("d1", "D1", "pending", ["b1"], { checks }),
    stage("e1", "E1", "running", ["b1"], { checks, ...awaiting }),
    stage("f1", "F1", "running", ["b1"], { checks }),
  ];
  const withData = withRuns("rp-3", stages).map((s) => ({ ...s, model: "fake-model", executor: "headless" }));
  const plan_ = (p: Partial<PlanView> & Pick<PlanView, "id" | "stages">) => plan(p);
  const planView = plan_({ id: "rp-3", title: "Plan de prueba", description: "Etapas fake para la revision.", stages: withData, summary: "3 done", max_parallel: 3, finish_cfg: ["commit", "handoff", "merge", "tests"] });
  const agents: Agent[] = withData.map((s) => agentFor(s, "rp-3", s.status === "running" ? { live: live("working") } : {}));
  const run = (st: StageView, name: string, ok: boolean, at: number): Agent => ({
    id: `${st.session}-${name}-${at}`, kind: "delegate", dir: ROOT_B, started: ago(at), ended: ago(at - 1), running: false,
    exit: ok ? 0 : 1, output: 1_500, parent: st.session, role: name, name, title: name, backend: "fake", model: "fake-model",
    status: ok ? "done" : "failed", verdict: ok ? "ok" : "fail", error: ok ? undefined : "exit 1",
  }) as Agent;
  for (const st of withData) {
    if (st.status !== "done") continue;
    agents.push(run(st, "implement", true, 30), run(st, "review", true, 26), run(st, "tests", true, 22), run(st, "lint-docs", false, 18), run(st, "lint-docs", true, 16));
  }
  return { plan: planView, agents: [...agents, ...finishAgents()] };
}
const finishAgents = (): Agent[] => [];

// Big plan: fourteen stages with several branches (Jerarquía, Property,
// Structures, Units...). Mixed statuses so every node state is visible.
function bigPlan(): PlanView {
  const stages: StageView[] = [
    stage("base", "Base types", "done"),
    stage("jerarquia", "Jerarquía", "done", ["base"]),
    stage("property", "Property", "running", ["base"]),
    stage("structures", "Structures", "pending", ["jerarquia"]),
    stage("units", "Units", "done", ["jerarquia"]),
    stage("conversions", "Conversions", "pending", ["units", "property"]),
    stage("dates", "Dates", "done", ["base"]),
    stage("parsing", "Parsing", "running", ["dates"]),
    stage("formatting", "Formatting", "failed", ["parsing"], { error: "go test ./format: TestRound failed (2 cases)" }),
    stage("errors", "Errors", "pending", ["structures"]),
    stage("docs", "Docs", "pending", ["conversions"]),
    stage("cli", "CLI", "blocked", ["formatting"]),
    stage("bench", "Benchmarks", "pending", ["structures", "units"]),
    stage("release-notes", "Release notes", "pending", ["docs", "cli", "bench"]),
  ];
  return plan({
    id: "units-refactor", title: "Units and quantities refactor",
    description: "Split the unit model from the quantity model. Conversions move to their own package, parsing and formatting follow. Keep the public API stable until the last stage.",
    stages: withRuns("units-refactor", stages), summary: "5 of 14 stages done", max_parallel: 3, finish_cfg: ["commit", "handoff", "merge", "tests"],
  });
}

// A stage in an approval wait, a gate and a merge conflict question.
function attentionPlan(): PlanView {
  const stages: StageView[] = [
    stage("models", "Models", "done", [], { on_done: "ask" }),
    stage("store", "Store", "done", ["models"]),
    stage("handlers", "Handlers", "running", ["models"], { phase: "awaiting_approval", ask: undefined }),
    stage("metrics", "Metrics", "failed", ["store"], { error: "tests: 3 failing (race detector)" }),
    stage("wire", "Wire format", "blocked", ["handlers", "metrics"], { error: "waiting for metrics" }),
    stage("ui", "Dashboard", "pending", ["wire"]),
  ];
  const finish: FinishStep[] = [
    { name: "handoff", status: "done" },
    { name: "merge", status: "pending", note: "1 conflict in go.mod", merged: { "plan/store": true, "plan/models": true, "plan/handlers": false } },
    { name: "tests", status: "pending" },
  ];
  return plan({
    id: "billing-events", title: "Billing events", description: "Emit and store billing events, with a metrics view.",
    stages, summary: "2 of 6 stages done, 1 needs approval", finish, finish_cfg: ["handoff", "merge", "tests"],
  });
}


// The plan from the user's screenshot: Jerarquía and Property feed Structures,
// Árbol tipado and Features feed Units, so each pair shares one card. Every
// stage runs tests, review and commit; the finished stage has several runs.
function userPlan(): PlanView {
  const st = (id: string, title: string, status: string, depends: string[], extra: Partial<StageView> = {}) =>
    stage(id, title, status, depends, {
      executor: "session", backend: "claude", model: "sonnet", effort: "medium",
      session: `units-${id}`, steps: [[{ name: "review", role: "review" }], [{ name: "tests", role: "tests" }]],
      ...extra,
    });
  const stages: StageView[] = [
    st("base", "Tipos base", "done", [], { started: ago(200), ended: ago(150), commits: ["3f1a2c0 feat(units): base types"] }),
    st("jerarquia", "Jerarquía (Move, Remove, Compact)", "pending", ["base"]),
    st("property", "Property", "pending", ["base"]),
    st("arbol", "Árbol tipado", "pending", ["base"]),
    st("features", "Features en cualquier ubicación", "pending", ["base"]),
    st("structures", "Structures", "pending", ["jerarquia", "property"]),
    st("units", "Units", "pending", ["structures", "arbol", "features"]),
    st("paridad", "Matriz de paridad", "pending", ["units"]),
  ];
  return plan({
    id: "units-v2", title: "Revisión de v2, backend", description: "Units and quantities, split into packages.",
    stages, summary: "1 of 8 stages done", max_parallel: 2, finish_cfg: ["commit", "handoff", "merge", "tests"],
  });
}

// Delegated checks of the finished stage: review once, tests run twice (fail, then pass).
function userPlanChecks(p: PlanView): Agent[] {
  const parent = `${p.id}-base`;
  const base = p.stages[0];
  return [
    { id: "u-review", kind: "delegate", dir: ROOT_B, started: ago(170), ended: ago(168), running: false, exit: 0, output: 3_000,
      parent: base.session, role: "review", name: "review", title: "review", backend: "claude", model: "opus", status: "done", verdict: "ok", answer: "No problems found." },
    { id: "u-tests-1", kind: "delegate", dir: ROOT_B, started: ago(167), ended: ago(160), running: false, exit: 1, output: 900,
      parent: base.session, role: "tests", name: "tests", title: "tests", backend: "claude", model: "haiku", status: "failed", verdict: "fail", error: "exit 1: 2 tests failed" },
    { id: "u-tests-2", kind: "delegate", dir: ROOT_B, started: ago(158), ended: ago(152), running: false, exit: 0, output: 1_200,
      parent: base.session, role: "tests", name: "tests", title: "tests", backend: "claude", model: "haiku", status: "done", verdict: "ok" },
  ].map((a) => ({ ...a, parent: parent === "" ? a.parent : base.session })) as Agent[];
}

export function buildSnapshot(scenario: Scenario): Snapshot {
  if (scenario === "empty") return { time: ago(0), projects: [] };

  const planA = smallPlan();
  const planB = bigPlan();
  const planC = attentionPlan();
  const planD = plan({ id: "old-cache", title: "Cache layer", stages: [stage("done", "Cache", "done")], complete: true, finished: true, active: false, summary: "1 of 1 stages done" });

  const agentsA: Agent[] = [
    ...planA.stages.map((s) => agentFor(s, planA.id)),
    { id: "s-main", kind: "session", dir: ROOT_A, name: "main", started: ago(70), running: true, exit: 0, output: 20_000, live: live("idle", { activity: undefined }) },
  ];
  const planBAgents: Agent[] = [...planB.stages.map((s) => agentFor(s, planB.id, s.id === "formatting" ? { status: "failed", running: false, exit: 1, error: planB.stages[8].error } : {})), ...checkRuns(planB.id, planB.stages)];
  const tests: Agent = {
    id: "tests-parsing", kind: "delegate", dir: ROOT_B, started: ago(6), running: true, exit: 0, output: 130_000,
    parent: `${planB.id}-parsing`, role: "tests", name: "tests", title: "tests", backend: "claude", model: "haiku", stoppable: true,
    live: live("working", { activity: "Bash", model: "haiku" }),
    brief: "Run go test ./parse ./format -race and report the failing cases.",
  };
  const review: Agent = {
    id: "review-units", kind: "delegate", dir: ROOT_B, started: ago(3), running: false, exit: 0, output: 4_000,
    parent: `${planB.id}-units`, role: "review", name: "review", title: "review", backend: "claude", model: "opus", status: "done",
    verdict: "ok", answer: "No problems found in the unit conversions.",
  };
  const agentsB: Agent[] = [...planBAgents, tests, review];

  const planCAgents: Agent[] = planC.stages.map((s) => agentFor(s, planC.id, s.id === "handlers"
    ? { workflow: "awaiting_approval", phase: "awaiting_approval", live: live("permission", { permission: { tool: "Bash", summary: "rm -rf ./tmp/cache && go run ./cmd/migrate", since: ago(2) } }) }
    : s.id === "metrics" ? { status: "failed", running: false, exit: 1, error: "tests: 3 failing" } : {}));
  const ask: Agent = {
    id: "main-ask", kind: "session", dir: ROOT_A, name: "orchestrator", started: ago(40), running: true, exit: 0, output: 9_000,
    live: live("waiting_input"),
    ask: { id: "q-1", text: "The rate limiter can be per key or per IP. Which should the settings page default to?", kind: "single",
      options: ["Per API key", "Per IP", "Per key, with an IP fallback"], recommended: 2, asked: ago(4), role: "planner", session: "main-ask", plan: planA.id } as Question,
  };
  const subagentsC: Agent[] = [
    { id: "sub-1", kind: "delegate", dir: ROOT_A, started: ago(9), running: true, exit: 0, output: 12_000, parent: `${planC.id}-handlers`, role: "review", name: "review", title: "review", backend: "claude", model: "opus", live: live("working", { activity: "Read" }) },
    { id: "sub-2", kind: "delegate", dir: ROOT_A, started: ago(8), running: false, exit: 1, output: 800, parent: `${planC.id}-metrics`, role: "tests", name: "tests", title: "tests", backend: "claude", model: "haiku", status: "failed", error: "exit 1: 3 tests failed" },
  ];
  const questionsC: Question[] = [
    { id: "q-merge", plan: planC.id, stage: "wire", role: "merge", text: "go.mod conflicts between plan/store and plan/models. Keep both requirements?", kind: "single",
      options: ["Keep both", "Take plan/store", "Take plan/models"], recommended: 0, asked: ago(5), dir: ROOT_B },
  ];
  const questionsA: Question[] = [
    { id: "q-multi", kind: "multi", text: "Which storage should the usage counters use?", options: ["SQLite", "In memory", "Redis"], asked: ago(12), dir: ROOT_A, session: "main-ask" },
  ];

  const sel = (s: Scenario) => s;
  const pick = (ps: Project[]): Project[] => ps;

  switch (sel(scenario)) {
    case "big-plan":
      return { time: ago(0), projects: pick([project(ROOT_B, "billing-api", true, planBAgents.concat(), [planB], [])]) };
    case "running":
      return { time: ago(0), projects: pick([project(ROOT_B, "billing-api", true, agentsB, [planB], [])]) };
    case "real-plan": {
      const rp = realPlan();
      return { time: ago(0), projects: pick([project(ROOT_B, "repo", true, rp.agents, [rp.plan], [])]) };
    }
    case "user-plan": {
      const pu = userPlan();
      const base = pu.stages[0];
      const baseAgent: Agent = { id: base.session!, kind: "session", dir: ROOT_B, started: ago(200), running: false, exit: 0, output: 9_000,
        plan: pu.id, stage: base.id, status: "done", title: base.title, backend: "claude", model: "sonnet", effort: "medium", role: "executor" };
      return { time: ago(0), projects: pick([project(ROOT_B, "billing-api", true, [baseAgent, ...userPlanChecks(pu)], [pu], [])]) };
    }
    case "attention":
      return { time: ago(0), projects: pick([project(ROOT_A, "better-code", true, [...planCAgents, ...subagentsC, ask], [planC, planA], [...questionsC, ...questionsA])]) };
    case "error":
      return { time: ago(0), projects: [] };
    default:
      return {
        time: ago(0),
        projects: [
          project(ROOT_A, "better-code", true, [...agentsA, ask], [planA, planD], [...questionsA]),
          project(ROOT_B, "billing-api", true, agentsB, [planB], []),
          project(ROOT_C, "design-system", false, [], [], []),
        ],
      };
  }
}

function project(root: string, name: string, active: boolean, agents: Agent[], plans: PlanView[], questions: Question[]): Project {
  return { root, name, active, agents, plans, questions };
}

// Stored state the PUT endpoints change. Starts from these defaults.
export function initialSettings() {
  const prompts: PromptSetting[] = [
    { key: "stage.executor", description: "Prompt for the agent that runs a stage.", vars: ["title", "brief"], default: "You are running stage {{.title}}.\n{{.brief}}", value: "You are running stage {{.title}}.\n{{.brief}}", custom: false },
    { key: "stage.review", description: "Review step after a stage turn.", vars: ["diff"], default: "Review the diff below.\n{{.diff}}", value: "Review the diff below, focus on races.\n{{.diff}}", custom: true },
    { key: "commit", description: "Commit message prompt.", default: "Write a Conventional Commit for the staged changes.", value: "Write a Conventional Commit for the staged changes.", custom: false },
  ];
  const global: GlobalSettings = { config: { ...CFG }, path: "~/.better-code/config.yml", running: CFG.dashboard };
  const telegram: TelegramSettings = { path: "~/.better-code/telegram.json", users: [], token_set: false, from_env: false };
  const backends: BackendsSettings = {
    scope: "", path: "~/.better-code/backends.yml", exists: true,
    backends: [{ name: "gemini", installed: true, spec: { command: "gemini", args: ["-p"], env: {}, response: { format: "text" } } }],
    inherited: [],
    presets: [
      { name: "codex", installed: false, spec: { command: "codex", env: {}, response: {} } },
      { name: "opencode", installed: true, spec: { command: "opencode", env: {}, response: {} } },
    ],
  };
  return { prompts, global, telegram, backends };
}

export function projectSettings(snap: Snapshot): ProjectSettings[] {
  const cfg = { steps: [], on_done: "auto", after_approval: [], hold: [], max_review_rounds: 2, commit_prompt: "", read_guard: { enabled: true, min_lines: 300 } };
  return snap.projects.map((p) => ({ root: p.root, name: p.name, path: `${p.root}/.better-code.yml`, config: cfg, defaults: cfg, stored: p.name !== "design-system" }));
}

export function backendInfo() {
  return [
    { name: "claude", models: ["opus", "sonnet", "haiku"], default_model: "sonnet", efforts: ["low", "medium", "high"], default_effort: "medium" },
    { name: "gemini", models: ["gemini-2.5-pro"], efforts: [] },
  ];
}

// Transcript lines for a headless or stage agent: the stream sends them as
// base64 chunks, the same as the daemon does. `long` gives a few hundred entries.
export function transcriptLines(agentId: string, long: boolean): string[] {
  const out: unknown[] = [
    { kind: "phase", text: "Implementing" },
    { kind: "sent", step: "executor", text: "Implement the stage: " + agentId + ". Keep public API stable." },
    { kind: "bc", text: "bc note: read plan context" },
  ];
  const n = long ? 120 : 6;
  for (let i = 0; i < n; i++) {
    const id = `t${i}`;
    out.push({ kind: "agent", step: "executor", text: `Step ${i + 1}: updating the quantity model and its tests.` });
    out.push({ kind: "tool", step: "executor", id, tool: "Bash", input: i % 3 === 0 ? "go test ./units -run TestConvert -count=1" : "rg -n \"Unit\" internal/units" });
    out.push({ kind: "result", id, output: i % 3 === 0 ? "ok  \tunits\t0.41s" : "internal/units/unit.go:12: type Unit struct {" });
    if (i % 10 === 9) out.push({ kind: "output", text: `\u001b[32m✓\u001b[0m checkpoint ${i + 1}\n` });
  }
  out.push({ kind: "agent", step: "executor", text: "Done. Tests pass." });
  return out.map((e) => JSON.stringify(e));
}

export function consoleText(name: string): string {
  return `\u001b[1m${name}\u001b[0m ready\r\n\u001b[32m>\u001b[0m fixture terminal output\r\n` +
    Array.from({ length: 24 }, (_, i) => `  line ${i + 1}: the agent is reading files\r\n`).join("");
}
