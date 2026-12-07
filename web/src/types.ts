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
}

export interface StageView {
  id: string;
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
}

export interface PlanView {
  id: string;
  created: string;
  started: boolean;
  complete: boolean;
  active: boolean;
  summary: string;
  base: string;
  stages: StageView[];
}

export interface Project {
  root: string;
  name: string;
  active: boolean;
  agents: Agent[];
  plans: PlanView[];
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
