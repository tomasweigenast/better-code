export type AgentKind = "session" | "stage" | "headless" | "delegate";

export interface Agent {
  id: string;
  name?: string;
  resumed?: boolean;
  kind: AgentKind;
  dir: string;
  command?: string[];
  started: string;
  running: boolean;
  exit: number;
  rows?: number;
  cols?: number;
  output: number;
  workflow?: string;
  approval?: { reason?: string; after?: string[] };
  check_decision?: string;
  plan?: string;
  stage?: string;
  title?: string;
  status?: string;
  phase?: string;
  backend?: string;
  model?: string;
  // delegations (kind "delegate")
  parent?: string;
  stoppable?: boolean;
  // set while a stalled agent waits for the user to pick another one
  waiting?: string;
  switches?: string[];
  role?: string;
  effort?: string;
  brief?: string;
  answer?: string;
  error?: string;
  ended?: string;
  // workflow steps: group, fix round and verdict
  group?: number;
  round?: number;
  verdict?: "ok" | "fix" | "fail";
  attached?: number;
  prompt?: string;
  // pending bc ask question
  ask?: Question;
  live?: LiveSession;
}

export type LiveState = "working" | "permission" | "waiting_input" | "idle" | "compacting" | "stuck";

// LiveSession is what a session is doing right now (hooks, status line,
// transcript).
export interface LiveSession {
  state: LiveState;
  activity?: string;
  activity_since?: string;
  permission?: { tool: string; summary?: string; since: string; suggestions?: boolean };
  context?: number;
  cost?: number;
  model?: string;
  input_tokens?: number;
  output_tokens?: number;
  todos?: { done: number; total: number; current?: string };
  diff?: { files: number; added: number; removed: number; stat?: string };
  last_event_at?: string;
  error?: string;
}

export interface Question {
  id: string;
  plan?: string;
  stage?: string;
  session?: string;
  role?: string;
  dir?: string;
  text: string;
  kind?: "input" | "single" | "multi";
  options?: string[];
  recommended?: number;
  asked: string;
}

export interface Reply {
  selected?: number[];
  other?: string;
  notes?: Record<number, string>;
  text?: string;
}

// Step is one agent that runs after a stage's turn: a preset (review, tests)
// or a custom agent with its own prompt.
export type ACPPolicy = "auto" | "manual" | "strict";

export interface Step {
  acp_policy?: ACPPolicy | "";
  name: string;
  role: "review" | "tests" | "custom";
  prompt?: string;
  edits?: boolean;
  backend?: string;
  model?: string;
  effort?: string;
}

export type CheckRole = "review" | "tests";
export type CheckAgent = { backend?: string; model?: string; effort?: string; acp_policy?: ACPPolicy | "" };
export type CheckAgentEdit = CheckAgent & { all?: boolean };

export interface StageEdit {
  check_agents?: Partial<Record<CheckRole, CheckAgentEdit>>;
  steps?: Step[][];
  executor?: string;
  backend?: string;
  model?: string;
  effort?: string;
  permission_mode?: string;
  tests_by?: string;
  on_done?: string;
  checks?: string[];
  max_rounds?: number;
  max_parallel?: number;
  prompt?: string;
  // threshold -1 clears it (the project's setting applies again)
  compact?: Compact;
  // plan settings only: steps once every stage is done
  finish?: string[];
  merge_branch?: string;
  pr_base?: string;
}

// Compact: send /compact when a session's turn ends and its steps start,
// always (after_steps) or when context used >= threshold % (0 = never).
export interface Compact { after_steps: boolean; threshold: number }

export interface StageView {
  step_settings?: Step[][];
  id: string;
  steps?: Step[][];
  title?: string;
  kind: string;
  executor: string;
  backend?: string;
  model?: string;
  depends_on?: string[];
  status: string;
  phase?: string;
  session?: string;
  error?: string;
  started?: string;
  ended?: string;
  attempts?: number;
  question?: string;
  ask?: Question;
  prompt?: string;
  worktree?: string;
  effort?: string;
  permission_mode?: string;
  tests_by?: string;
  checks: string[];
  on_done?: string;
  max_rounds: number;
  compact?: Compact;
  live?: LiveSession;
  // the stage branch's own commits ("sha subject")
  commits?: string[];
}

// FinishStep is one step after every stage is done: handoff (sending the
// rest to the main session), merge, tests, push, pr, clean.
export interface FinishStep {
  name: string;
  status: "pending" | "sent" | "done" | "failed" | "skipped";
  note?: string;
  // merge: stage branch -> found in the main checkout by git
  merged?: Record<string, boolean>;
  updated?: string;
}

export interface PlanView {
  id: string;
  title?: string;
  description?: string;
  on_done?: string;
  created: string;
  started: boolean;
  complete: boolean;
  active: boolean;
  summary: string;
  base: string;
  stages: StageView[];
  cost?: number;
  max_parallel: number;
  defaults?: PlanDefaults;
  check_agents?: Partial<Record<CheckRole, CheckAgent>>;
  pending_checks: Partial<Record<CheckRole, { inherited: number; explicit: number }>>;
  // configured finish steps (commit, merge, tests, push, pr, clean)
  finish_cfg: string[];
  // their progress once the stages are done (handoff first)
  finish: FinishStep[];
  handoff?: string;
  // the session that will get them, unset when the plan was sent from outside one
  main_session?: string;
  finished: boolean;
  merge_branch?: string;
  pr_base?: string;
}

// PlanDefaults are the plan-wide stage options as written in plan.yml.
export interface PlanDefaults {
  executor?: string;
  backend?: string;
  model?: string;
  effort?: string;
  permission_mode?: string;
  tests_by?: string;
  checks?: string[];
  steps?: Step[][];
  on_done?: string;
  max_rounds?: number;
  compact?: Compact;
}

export interface Project {
  root: string;
  name: string;
  active: boolean;
  agents: Agent[];
  plans: PlanView[];
  questions: Question[];
  memory_pending?: number;
}

export interface Snapshot {
  time: string;
  projects: Project[];
  /** Pending memory proposals per project root. */
  memory_pending?: Record<string, number>;
}

export interface BusEvent {
  time: string;
  session_id: string;
  name: string;
  payload?: Record<string, unknown> | null;
}

export interface DashboardConfig {
  enabled: boolean;
  port: number;
  bind: string;
}

export interface GlobalConfig {
  dashboard: DashboardConfig;
  editor?: string;
  stuck_minutes?: number;
  agent_idle_minutes?: number;
  on_agent_stall?: "" | "ask" | "fallback" | "fail";
  // runs a plan's finish steps when it has no main session (default sonnet, "none" = off)
  handoff_model?: string;
  telemetry: boolean;
  memory?: MemoryConfig;
}

/** The memory section of config.yml (the daemon reads it on each use). */
export interface MemoryConfig {
  enabled: boolean;
  extract: boolean;
  llm_recall: boolean;
  backend?: string;
  model?: string;
}

export interface GlobalSettings {
  config: GlobalConfig;
  path: string;
  running: DashboardConfig;
}

export interface PromptSetting {
  key: string;
  description: string;
  vars?: string[];
  default: string;
  value: string;
  custom: boolean;
}

export interface ReadGuard {
  enabled: boolean;
  min_lines: number;
}

// ProjectConfig is the editable part of a project's workflow config.
export interface ProjectConfig {
  steps: Step[][];
  on_done: string;
  after_approval: string[];
  hold: string[];
  max_review_rounds: number;
  commit_prompt: string;
  read_guard: ReadGuard;
  compact?: Compact;
}

export interface ProjectSettings {
  root: string;
  name: string;
  path: string;
  config: ProjectConfig;
  defaults: ProjectConfig;
  stored: boolean;
}

// ExecSpec is a CLI backend from backends.yml.
export interface ExecSpec {
  transport?: "acp";
  acp_policy?: ACPPolicy | "";
  acp_allow_commands?: string[];
  efforts?: string[];
  default_effort?: string;
  command: string;
  args?: string[];
  edit_args?: string[];
  run_args?: string[];
  input?: string;
  model?: string;
  models?: Record<string, string>;
  timeout?: string;
  env: { inherit?: string[]; values?: Record<string, string> };
  response: { format?: string; pointer?: string; match?: Record<string, string>; take?: string };
  fallback?: string[];
}

export interface BackendEntry {
  name: string;
  spec: ExecSpec;
  installed: boolean;
}

export interface BackendsSettings {
  scope: string;
  path: string;
  exists: boolean;
  backends: BackendEntry[];
  inherited: BackendEntry[];
  presets: BackendEntry[];
}

export interface TelegramSettings {
  path: string;
  users: number[];
  token_set: boolean;
  from_env: boolean;
}

export interface BackendInfo {
  name: string;
  models: string[];
  default_model?: string;
  efforts: string[];
  default_effort?: string;
}

// ---- Project memory (internal/memory, served under /api/memory) ----

export type MemoryType = "decision" | "convention" | "gotcha" | "fact";

export interface MemoryProvenance {
  author?: string; // backend/model, e.g. "claude/sonnet" or "dashboard"
  stage?: string;
  role?: string;
  plan?: string;
  src?: string; // cli, propose, approve, extract, dashboard
}

export interface MemoryRevision {
  title: string;
  content: string;
  type: MemoryType;
  updated_at: string;
}

export interface Memory {
  id: number;
  project: string;
  type: MemoryType;
  title: string;
  content?: string;
  topic_key?: string;
  pinned: boolean;
  revision: number;
  author?: string;
  stage?: string;
  role?: string;
  plan?: string;
  source?: string;
  created_at: string;
  updated_at: string;
  score?: number;
  history?: MemoryRevision[];
}

export interface Proposal {
  id: string;
  project: string;
  status: "pending" | "approved" | "rejected";
  type: MemoryType;
  title: string;
  content: string;
  topic_key?: string;
  source: MemoryProvenance;
  memory?: number;
  reason?: string;
  created_at: string;
  updated_at: string;
}

/** How a list or search was answered: the most recent, text match, the model, or nothing. */
export type RecallMethod = "list" | "recent" | "text" | "llm" | "none";

export interface MemoryList {
  hits: Memory[] | null;
  method: RecallMethod;
  note?: string;
}

export interface EngramState {
  running: boolean;
  pid?: number;
  version?: string;
  socket?: string;
  restarts: number;
  since?: string;
  error?: string;
}

export interface MemoryStatus {
  enabled: boolean;
  installed: boolean;
  version: string;
  binary: string;
  engram: EngramState;
  running: boolean;
  extract: boolean;
  llm_recall: boolean;
  backend: string;
  model: string;
  /** What the memory model (recall and proposals) has cost since the daemon started. */
  llm_cost_usd?: number;
}

/** One line of the memory activity feed: the payload of a bc.memory event. */
export interface MemoryEvent {
  kind: "saved" | "updated" | "pinned" | "deleted" | "recalled" | "proposed" | "approved" | "rejected" | "engram" | "extracting";
  project: string;
  root?: string;
  time: string;
  id?: number;
  proposal?: string;
  type?: MemoryType;
  title?: string;
  author?: string;
  stage?: string;
  role?: string;
  plan?: string;
  query?: string;
  count?: number;
  method?: RecallMethod;
  note?: string;
}

export interface ApproveResult {
  id: string;
  memory?: Memory;
  error?: string;
}

export interface ProposalEdit {
  type?: MemoryType;
  title?: string;
  content?: string;
  topic_key?: string;
}

export interface MemoryDraft {
  type: MemoryType;
  title: string;
  content: string;
  topic_key?: string;
}
