export type AgentKind = "session" | "stage" | "headless" | "delegate";

export interface Agent {
  id: string;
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
  plan?: string;
  stage?: string;
  title?: string;
  status?: string;
  phase?: string;
  backend?: string;
  model?: string;
  // delegations (kind "delegate")
  parent?: string;
  role?: string;
  effort?: string;
  brief?: string;
  answer?: string;
  error?: string;
  ended?: string;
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
export interface Step {
  name: string;
  role: "review" | "tests" | "custom";
  prompt?: string;
  edits?: boolean;
  backend?: string;
  model?: string;
  effort?: string;
}

export interface StageEdit {
  steps?: Step[][];
  executor?: string;
  backend?: string;
  model?: string;
  effort?: string;
  permission_mode?: string;
  on_done?: string;
  checks?: string[];
  max_rounds?: number;
}

export interface StageView {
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
  checks: string[];
  on_done?: string;
  max_rounds: number;
  live?: LiveSession;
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
}

export interface Project {
  root: string;
  name: string;
  active: boolean;
  agents: Agent[];
  plans: PlanView[];
  questions: Question[];
}

export interface Snapshot {
  time: string;
  projects: Project[];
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

export interface GlobalSettings {
  config: { dashboard: DashboardConfig };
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

export interface ProjectSettings {
  root: string;
  name: string;
  path: string;
  yaml: string;
  stored: boolean;
}

export interface FileSettings {
  path: string;
  yaml: string;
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
}
