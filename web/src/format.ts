import type { Agent, BusEvent, LiveSession, Project } from "./types";

export function ago(iso: string | undefined, now = Date.now()): string {
  if (!iso) return "";
  const t = Date.parse(iso);
  if (!t || t < 0) return "";
  const s = Math.max(0, Math.round((now - t) / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 48) return `${h}h ${m % 60}m`;
  return `${Math.floor(h / 24)}d`;
}

// duration renders a span of milliseconds: 12s, 3m 05s, 1h 02m.
export function duration(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${String(s % 60).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}

export function clock(iso: string): string {
  const d = new Date(iso);
  return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
}

// state is the one word that best describes what an agent is doing.
export type State = "waiting" | "working" | "idle" | "failed" | "done" | "exited";

export function agentState(a: Agent): State {
  const phase = a.workflow || a.phase || "";
  if (a.running && (a.ask || phase === "awaiting_approval" || phase === "awaiting_checks" || a.live?.permission)) return "waiting";
  if (!a.running) {
    // Plan stages: the stage status is the truth (bc kills a stage's session
    // once it is done, so its exit code says nothing).
    if (a.status) return a.status === "failed" ? "failed" : a.status === "done" ? "done" : "exited";
    if (a.exit !== 0) return a.kind === "session" ? "exited" : "failed";
    return a.kind === "session" ? "exited" : "done";
  }
  if (phase === "idle") return "idle";
  return "working";
}

export const stateLabel: Record<State, string> = {
  waiting: "Needs approval",
  working: "Working",
  idle: "Idle",
  failed: "Failed",
  done: "Done",
  exited: "Exited",
};

// badgeLabel is the state badge text, refined by the session's live state.
export function badgeLabel(a: Agent): string {
  if (a.ask) return "Needs your answer";
  if (a.running && !a.live?.permission) {
    const phase = a.workflow || a.phase;
    if (phase === "waiting_confirmation") return "Waiting for agent confirmation";
    if (phase === "awaiting_checks") return "Awaiting checks decision";
  }
  const st = agentState(a);
  if (a.running) {
    const l = liveLabel(a.live);
    if (l) return l;
  }
  return stateLabel[st];
}

// liveLabel names live states worth a badge of their own.
export function liveLabel(l: LiveSession | undefined): string {
  if (!l) return "";
  if (l.permission) return "Needs permission";
  switch (l.state) {
    case "waiting_input":
      return "Waiting for input";
    case "compacting":
      return "Compacting";
    case "stuck":
      return "Stuck";
  }
  return "";
}

// liveLine summarizes live data: "Bash: go test ./... · 42s · ctx 42% · $0.12 · 3/5 todos".
export function liveLine(l: LiveSession | undefined, now = Date.now()): string {
  if (!l) return "";
  const parts: string[] = [];
  if (l.activity && (l.state === "working" || l.state === "compacting" || l.state === "stuck")) {
    parts.push(l.activity + (l.activity_since ? ` · ${ago(l.activity_since, now)}` : ""));
  }
  if (l.context) parts.push(`ctx ${Math.round(l.context)}%`);
  if (l.cost) parts.push(money(l.cost));
  if (l.todos && l.todos.total) parts.push(`${l.todos.done}/${l.todos.total} todos`);
  return parts.join(" · ");
}

export function money(usd: number): string {
  return `$${usd.toFixed(2)}`;
}

export function agentName(a: Agent): string {
  if (a.kind === "delegate") return `↳ ${a.role || "agent"}`;
  if (a.stage) return a.title || a.stage;
  if (a.name) return a.name;
  const cmd = a.command ?? [];
  if (cmd[0] === "claude") return "Claude";
  return cmd.slice(0, 3).join(" ") || a.id;
}

export function agentRole(a: Agent): string {
  if (a.kind === "delegate") {
    const via = [a.backend, a.model].filter(Boolean).join("/");
    return `Delegated agent${via ? `, ${via}` : ""}${a.parent ? ` of ${a.parent}` : ""}`;
  }
  if (a.kind === "headless") return `Headless stage of ${a.plan}${a.backend ? `, ${a.backend}` : ""}`;
  if (a.kind === "stage") return `Session stage of ${a.plan}`;
  return a.workflow ? "Session with workflow" : "Interactive session";
}

export function humanize(s: string | undefined): string {
  if (!s) return "";
  return s.replace(/_/g, " ");
}

// projectOf maps an event to a project root using the snapshot.
export function projectOf(e: BusEvent, projects: Project[]): string | null {
  const p = e.payload ?? {};
  for (const pr of projects) {
    if (e.session_id && pr.agents.some((a) => a.id === e.session_id)) return pr.root;
    if (e.name === "bc.delegate" && typeof p.id === "string" && pr.agents.some((a) => a.id === p.id)) return pr.root;
    if (typeof p.plan === "string" && pr.plans.some((pl) => pl.id === p.plan)) return pr.root;
  }
  return null;
}

export interface FeedLine {
  tone: "prompt" | "reply" | "ask" | "info" | "plan" | "life" | "warn";
  title: string;
  body?: string;
}

function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}

function clip(s: string, n = 280): string {
  s = s.trim();
  return s.length > n ? s.slice(0, n - 1) + "…" : s;
}

// describe turns a bus event into a feed line.
export function describe(e: BusEvent): FeedLine | null {
  const p = e.payload ?? {};
  switch (e.name) {
    case "UserPromptSubmit":
      return { tone: "prompt", title: "Prompt sent", body: clip(str(p.prompt)) };
    case "Stop":
    {
      const d = p.bc_diff as { files?: number; added?: number; removed?: number } | undefined;
      const diff = d && d.files ? `, ${d.files} files +${d.added ?? 0} −${d.removed ?? 0}` : "";
      return { tone: "reply", title: `Finished a turn${diff}`, body: clip(str(p.last_assistant_message).replace(/(?:^|\r?\n)BC_READY\s*$/, "")) };
    }
    case "Notification":
      if (p.bc_duplicate) return null; // the PermissionRequest line already shows it
      if (p.bc_api_error) return { tone: "warn", title: "API error", body: clip(str(p.message)) };
      if (p.bc_waiting) return { tone: "ask", title: "Waiting for your input", body: clip(str(p.message)) };
      return { tone: "ask", title: "Asking for attention", body: clip(str(p.message)) };
    case "PermissionRequest": {
      const input = (p.tool_input ?? {}) as Record<string, unknown>;
      const summary = str(input.command) || str(input.file_path) || str(input.url) || (Object.keys(input).length ? JSON.stringify(input) : "");
      return { tone: "ask", title: `Needs permission: ${str(p.tool_name) || "tool"}`, body: clip(summary) };
    }
    case "bc.tool_decision": {
      const d = str(p.decision) === "accept" ? "approved" : "rejected";
      return { tone: "info", title: `${str(p.tool) || "Tool"} ${d} (${str(p.source) || "?"})` };
    }
    case "PreCompact":
      return { tone: "info", title: "Compacting context" };
    case "bc.alert": {
      const kind = str(p.kind);
      const title = kind === "stuck" ? "Looks stuck" : kind === "context" ? "Context almost full" : kind === "plan_summary" ? "Plan finished" : "Alert";
      return { tone: kind === "plan_summary" ? "plan" : "warn", title, body: clip(str(p.text), 600) };
    }
    case "SessionStart":
      return { tone: "life", title: str(p.source) === "clear" ? "Context cleared" : "Claude started" };
    case "SessionEnd":
      return str(p.reason) === "clear" ? null : { tone: "life", title: "Claude ended", body: str(p.reason) };
    case "bc.workflow":
      return { tone: p.ask ? "ask" : "info", title: p.ask ? "Workflow needs a decision" : "Workflow", body: clip(str(p.text), 600) };
    case "bc.plan":
      if (p.echo) return null;
      return {
        tone: str(p.status) === "failed" ? "warn" : "plan",
        title: `Plan ${str(p.plan)}${p.stage ? ` / ${str(p.stage)}` : ""}${p.status ? `: ${humanize(str(p.status))}` : ""}`,
        body: clip(str(p.text), 600) || humanize(str(p.phase)),
      };
    case "bc.delegate": {
      const via = [str(p.backend), str(p.model)].filter(Boolean).join("/");
      const role = str(p.role) || "agent";
      if (p.action === "start") {
        return { tone: "info", title: `Delegated ${role} → ${via || "agent"}`, body: clip(str(p.brief)) };
      }
      return p.ok
        ? { tone: "reply", title: `Delegated ${role} finished`, body: clip(str(p.answer)) }
        : { tone: "warn", title: `Delegated ${role} failed`, body: clip(str(p.error)) };
    }
    case "bc.session": {
      const info = (p.info ?? {}) as { command?: string[]; exit?: number };
      const cmd = (info.command ?? []).slice(0, 2).join(" ");
      return p.action === "start"
        ? { tone: "life", title: "Session started", body: cmd }
        : { tone: info.exit ? "warn" : "life", title: `Session exited (${info.exit ?? 0})`, body: cmd };
    }
  }
  return { tone: "info", title: e.name };
}
