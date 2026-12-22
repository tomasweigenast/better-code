// Dev-only fake project memory for BC_FIXTURES=1: the /api/memory routes, the
// pending counts in the snapshot and a simulated live stream of bc.memory
// events. The simulation changes the fake state too, so a saved memory shows
// up in the list and a proposal in the queue, the way the daemon would.
import type { Memory, MemoryEvent, MemoryStatus, Proposal } from "../../src/types";

export const MEMORY_ROOT = "/work/better-code";

export type MemScenario = string;

interface MemState {
  status: MemoryStatus;
  memories: Memory[];
  proposals: Proposal[];
  activity: MemoryEvent[];
  nextId: number;
  nextProp: number;
}

const T0 = Date.now();
const ago = (min: number) => new Date(T0 - min * 60_000).toISOString();

const ENGRAM_OK = {
  running: true, pid: 48211, version: "v3.8.0", socket: "/Users/you/.better-code/engram/engram.sock",
  restarts: 0, since: ago(190),
};

const MEM_SEED: Omit<Memory, "project" | "created_at" | "updated_at">[] = [
  { id: 1, type: "decision", title: "Use SQLite with WAL for the usage counters", content: "Counters are written by many sessions at once. **WAL** lets readers continue during writes; keep the writer to one process.\n\n- Open with `_busy_timeout=5000`\n- Checkpoint on exit", pinned: true, revision: 3, author: "claude/opus", stage: "counters", plan: "metrics", source: "approve" },
  { id: 2, type: "convention", title: "Plan stages commit through bc, not the agent", content: "A stage's `commit` spec is committed by bc. Leftover changes are the agent's to commit.", pinned: false, revision: 1, author: "claude/sonnet", stage: "stages", source: "extract" },
  { id: 3, type: "gotcha", title: "The API rate limit is 10 requests per second per key", content: "Bursts above 10 req/s get 429 for about a minute. Batch the writes in `sync.go`, don't retry in a loop.", pinned: false, revision: 2, author: "claude/sonnet", stage: "sync", source: "propose" },
  { id: 4, type: "fact", title: "Dashboard port is 7777 unless BC_DASHBOARD_PORT is set", content: "The daemon serves the dashboard on 127.0.0.1. Tests use 7788 or any free port.", pinned: true, revision: 1, author: "dashboard", source: "dashboard" },
  { id: 5, type: "decision", title: "Keep migrations forward-only", content: "No down migrations. A bad migration is fixed by a new one.", pinned: false, revision: 1, author: "claude/opus", plan: "db", source: "cli" },
  { id: 6, type: "convention", title: "Errors wrap with %w and a lowercase verb", content: "Return `fmt.Errorf(\"load config: %w\", err)`. No capitals, no trailing punctuation.", pinned: false, revision: 1, author: "claude/sonnet", source: "extract" },
  { id: 7, type: "gotcha", title: "Vitest needs the fixture scenario cookie", content: "Without `bc_fixture` the fixtures answer with the default scenario, so screenshots drift.", pinned: false, revision: 1, author: "claude/haiku", stage: "web", source: "extract" },
  { id: 8, type: "fact", title: "Plan worktrees live under the project's .bc directory", content: "Stage worktrees are `bc/<plan>/<stage>` branches. Removing a plan deletes its logs, not the branches.", pinned: false, revision: 2, author: "claude/sonnet", plan: "worktrees", source: "extract" },
];

const PROP_SEED: Omit<Proposal, "project" | "created_at" | "updated_at">[] = [
  { id: "p-1", status: "pending", type: "gotcha", title: "Session names must be unique per project", content: "Two sessions with the same name make `bc attach` pick the first one. Use the id.", source: { author: "claude/sonnet", stage: "sessions", role: "memory", src: "extract" } },
  { id: "p-2", status: "pending", type: "convention", title: "Use `t.Cleanup` instead of defer in tests", content: "The fixture server closes after the test function returns, so `defer` is too early for goroutines started by the test.", source: { author: "claude/sonnet", stage: "tests", role: "memory", src: "extract" } },
  { id: "p-3", status: "pending", type: "decision", title: "Store run logs as JSON lines, not one file per turn", content: "One file per turn grew past 40k files on a busy machine. JSON lines per run keeps the directory small and makes tailing work.", source: { author: "claude/opus", stage: "logs", role: "memory", src: "extract" } },
  { id: "p-broken", status: "pending", type: "fact", title: "Dashboard port is 7777 unless BC_DASHBOARD_PORT is set", content: "Same as memory 4.", source: { author: "claude/haiku", stage: "docs", role: "memory", src: "extract" } },
];

function initial(scenario: MemScenario): MemState {
  const status: MemoryStatus = {
    enabled: scenario !== "memory-off", installed: scenario !== "memory-off", version: "v3.8.0",
    binary: "/Users/you/.better-code/engram/bin/engram",
    engram: scenario === "memory-down"
      ? { running: false, version: "v3.8.0", socket: "/Users/you/.better-code/engram/engram.sock", restarts: 2, since: ago(1), error: "exit status 1: database is locked" }
      : ENGRAM_OK,
    running: scenario !== "memory-down" && scenario !== "memory-off",
    extract: true, llm_recall: true, backend: "claude", model: "haiku",
  };
  const project = MEMORY_ROOT;
  const memories = scenario === "memory-empty" || scenario === "memory-off" ? [] : MEM_SEED.map((m, i) => ({
    ...m, project, created_at: ago(900 - i * 40), updated_at: ago(60 + i * 37),
    history: m.revision > 1 ? [{ title: `${m.title} (earlier)`, content: "The first wording, before it was corrected.", type: m.type, updated_at: ago(400) }] : undefined,
  }));
  const proposals = scenario === "memory-empty" || scenario === "memory-off" ? [] : PROP_SEED.map((p, i) => ({ ...p, project, created_at: ago(14 - i * 3), updated_at: ago(14 - i * 3) }));
  const activity: MemoryEvent[] = [
    { kind: "saved", project, root: MEMORY_ROOT, time: ago(70), id: 2, title: MEM_SEED[1].title, author: "claude/sonnet", stage: "stages", type: "convention" },
    { kind: "recalled", project, root: MEMORY_ROOT, time: ago(60), count: 3, method: "recent" },
    { kind: "recalled", project, root: MEMORY_ROOT, time: ago(50), query: "rate limit", count: 1, method: "text", author: "claude/sonnet", stage: "sync" },
    { kind: "proposed", project, root: MEMORY_ROOT, time: ago(14), proposal: "p-3", title: PROP_SEED[2].title, author: "claude/opus", stage: "logs" },
    { kind: "approved", project, root: MEMORY_ROOT, time: ago(9), id: 5, title: MEM_SEED[4].title, author: "claude/opus" },
    { kind: "pinned", project, root: MEMORY_ROOT, time: ago(4), id: 1, title: MEM_SEED[0].title },
  ];
  return { status, memories, proposals, activity: scenario === "memory-empty" || scenario === "memory-off" ? [] : activity, nextId: 20, nextProp: 10 };
}

const states = new Map<string, MemState>();
const queue: { scenario: string; ev: MemoryEvent }[] = [];

function stateOf(scenario: string): MemState {
  let st = states.get(scenario);
  if (!st) {
    st = initial(scenario as MemScenario);
    states.set(scenario, st);
    if (scenario !== "memory-off" && scenario !== "memory-down") startSimulation(scenario, st);
  }
  return st;
}

function emit(scenario: string, st: MemState, ev: Omit<MemoryEvent, "project" | "root" | "time">) {
  const full: MemoryEvent = { ...ev, project: MEMORY_ROOT, root: MEMORY_ROOT, time: new Date().toISOString() };
  st.activity = [...st.activity, full].slice(-100);
  queue.push({ scenario, ev: full });
}

// startSimulation makes the memory change on its own: a new proposal, a
// recall by an agent, a saved memory. Each one reaches the open page as a live event.
function startSimulation(scenario: string, st: MemState) {
  const script: (() => void)[] = [
    () => {
      const id = `p-${st.nextProp++}`;
      const title = "Retry idempotent saves with the same operation id";
      st.proposals = [{ id, project: MEMORY_ROOT, status: "pending", type: "convention", title, content: "Pass the proposal id as operation id so a retry does not save a duplicate.", source: { author: "claude/sonnet", stage: "saves", role: "memory", src: "extract" }, created_at: new Date().toISOString(), updated_at: new Date().toISOString() }, ...st.proposals];
      emit(scenario, st, { kind: "proposed", proposal: id, title, author: "claude/sonnet", stage: "saves" });
    },
    () => {
      emit(scenario, st, { kind: "recalled", query: "retry", count: 2, method: "text", author: "claude/sonnet", stage: "saves" });
    },
    () => {
      const id = st.nextId++;
      const now = new Date().toISOString();
      const title = "Engram socket lives under BC_HOME";
      st.memories = [{ id, project: MEMORY_ROOT, type: "fact", title, content: "The supervised engram process listens on a socket in the engram directory, never in ~/.engram.", pinned: false, revision: 1, author: "claude/haiku", stage: "memory", source: "cli", created_at: now, updated_at: now }, ...st.memories];
      emit(scenario, st, { kind: "saved", id, title, type: "fact", author: "claude/haiku", stage: "memory" });
    },
  ];
  let n = 0;
  const t = setInterval(() => {
    script[n % script.length]();
    n++;
  }, 11_000);
  (t as unknown as { unref?: () => void }).unref?.();
}

/** memDrain returns the next live event for a scenario, if any. */
export function memDrain(scenario: string): MemoryEvent | null {
  const i = queue.findIndex((q) => q.scenario === scenario);
  if (i < 0) return null;
  return queue.splice(i, 1)[0].ev;
}

/** memPending is the pending proposal count of the fixture project. */
export function memPending(scenario: string): Record<string, number> {
  const n = stateOf(scenario).proposals.length;
  return n > 0 ? { [MEMORY_ROOT]: n } : {};
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function memoryError(status: number, msg: string): [number, unknown] {
  return [status, { error: msg }];
}

function scored(m: Memory, q: string): number {
  const hay = `${m.title} ${m.content ?? ""}`.toLowerCase();
  return q.split(/\s+/).filter((w) => w && hay.includes(w)).length / Math.max(1, q.split(/\s+/).length);
}

// memRoute answers one /api/memory request for the scenario. It returns the
// status and the JSON body; a few answers wait, as the real model step does.
export async function memRoute(scenario: string, method: string, path: string, url: URL, body: unknown): Promise<[number, unknown]> {
  const st = stateOf(scenario);
  const sub = path.replace(/^\/api\/memory/, "");
  // The daemon answers "not running" (503) for every storage call while the engine is down.
  const storageCall = !/^\/(status|enable|disable|config)$/.test(sub);
  if (scenario === "memory-down" && storageCall) return [503, { error: "memory storage is not running" }];
  if (sub === "/config" && method === "POST") {
    const b = body as { extract?: boolean; llm_recall?: boolean; backend?: string; model?: string };
    st.status = { ...st.status, ...Object.fromEntries(Object.entries(b).filter(([, v]) => v !== undefined)) };
    return [200, st.status];
  }

  if (sub === "/status" && method === "GET") return [200, st.status];
  if (sub === "/enable" && method === "POST") {
    await sleep(2500);
    st.status = { ...st.status, enabled: true, installed: true, running: true, engram: ENGRAM_OK };
    return [200, st.status];
  }
  if (sub === "/disable" && method === "POST") {
    st.status = { ...st.status, enabled: false, running: false };
    return [200, {}];
  }
  if (sub === "/list" && method === "GET") {
    const q = (url.searchParams.get("q") ?? "").trim().toLowerCase();
    if (!q) {
      const hits = [...st.memories].sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at));
      return [200, { hits, method: "list" }];
    }
    const direct = st.memories.filter((m) => `${m.title} ${m.content ?? ""}`.toLowerCase().includes(q));
    if (direct.length > 0) {
      return [200, { hits: direct.map((m) => ({ ...m, score: scored(m, q) })), method: "text" }];
    }
    // Nothing by text: the model reads the list. Slow on purpose, so the progress shows.
    await sleep(3500);
    // The model may legitimately find nothing relevant: an answer, not an error.
    if (q.includes("nothing")) return [200, { hits: [], method: "llm", note: `the model read ${st.memories.length} memories` }];
    const picked = st.memories.slice(0, 2).map((m) => ({ ...m, score: 0.6 }));
    return [200, { hits: picked, method: "llm", note: `the model read ${st.memories.length} memories and picked 2` }];
  }
  if (sub === "/activity" && method === "GET") return [200, st.activity];
  if (sub === "/proposals" && method === "GET") {
    const status = url.searchParams.get("status") || "pending";
    return [200, st.proposals.filter((p) => p.status === status)];
  }
  if (sub === "" && method === "POST") {
    const b = body as { type: string; title: string; content: string; topic_key?: string };
    if (!b.title?.trim()) return memoryError(400, "title is required");
    const id = st.nextId++;
    const now = new Date().toISOString();
    const m: Memory = { id, project: MEMORY_ROOT, type: (b.type as Memory["type"]) || "fact", title: b.title, content: b.content, topic_key: b.topic_key, pinned: false, revision: 1, author: "dashboard", source: "dashboard", created_at: now, updated_at: now };
    st.memories = [m, ...st.memories];
    emit(scenario, st, { kind: "saved", id, title: m.title, type: m.type, author: "dashboard" });
    return [200, m];
  }
  if (sub === "/scan" && method === "POST") {
    emit(scenario, st, { kind: "extracting", role: "memory-scan", note: "start", author: "claude/sonnet" });
    return [200, { started: true, agent: "claude/sonnet" }];
  }
  const memPath = /^\/(\d+)(\/(update|pin|delete))?$/.exec(sub);
  if (memPath) {
    const id = Number(memPath[1]);
    const m = st.memories.find((x) => x.id === id);
    if (!m) return memoryError(400, `memory ${id} not found in this project`);
    const action = memPath[3];
    if (!action && method === "GET") return [200, { ...m, history: m.history ?? [] }];
    if (action === "update") {
      const patch = (body as { patch: Partial<Memory> }).patch;
      Object.assign(m, patch, { revision: m.revision + 1, updated_at: new Date().toISOString() });
      emit(scenario, st, { kind: "updated", id, title: m.title, type: m.type, author: "dashboard" });
      return [200, m];
    }
    if (action === "pin") {
      m.pinned = (body as { pinned: boolean }).pinned;
      emit(scenario, st, { kind: m.pinned ? "pinned" : "updated", id, title: m.title });
      return [200, m];
    }
    if (action === "delete") {
      st.memories = st.memories.filter((x) => x.id !== id);
      emit(scenario, st, { kind: "deleted", id, title: m.title });
      return [200, {}];
    }
  }
  const prop = /^\/proposals\/([^/]+)\/(edit|approve|reject)$/.exec(sub);
  if (prop && method === "POST") {
    const pid = decodeURIComponent(prop[1]);
    const p = st.proposals.find((x) => x.id === pid);
    if (!p) return memoryError(400, `no proposal "${pid}" in this project`);
    if (prop[2] === "edit") {
      const e = (body as { edit: Partial<Proposal> }).edit;
      Object.assign(p, e, { updated_at: new Date().toISOString() });
      return [200, p];
    }
    const res = await decideOne(st, scenario, p, prop[2] as "approve" | "reject");
    return [200, [res]];
  }
  if ((sub === "/proposals/approve" || sub === "/proposals/reject") && method === "POST") {
    const b = body as { ids: string[]; reason?: string };
    const out = [];
    for (const id of b.ids) {
      const p = st.proposals.find((x) => x.id === id);
      out.push(p ? await decideOne(st, scenario, p, sub.endsWith("approve") ? "approve" : "reject") : { id, error: `no proposal "${id}" in this project` });
    }
    return [200, out];
  }
  return [404, { error: `fixture: no memory handler for ${method} ${path}` }];
}

// decideOne approves or rejects a proposal. p-broken fails on purpose (a title
// already used), so the partial failure of a batch shows.
async function decideOne(st: MemState, scenario: string, p: Proposal, action: "approve" | "reject") {
  if (action === "approve" && p.id === "p-broken") {
    return { id: p.id, error: "a memory with this title and topic already exists (memory 4); edit the title or reject it" };
  }
  st.proposals = st.proposals.filter((x) => x.id !== p.id);
  if (action === "reject") {
    emit(scenario, st, { kind: "rejected", proposal: p.id, title: p.title });
    return { id: p.id };
  }
  const id = st.nextId++;
  const now = new Date().toISOString();
  const m: Memory = { id, project: MEMORY_ROOT, type: p.type, title: p.title, content: p.content, topic_key: p.topic_key, pinned: false, revision: 1, author: p.source.author, stage: p.source.stage, role: p.source.role, source: "approve", created_at: now, updated_at: now };
  st.memories = [m, ...st.memories];
  emit(scenario, st, { kind: "approved", id, proposal: p.id, title: p.title, author: p.source.author, stage: p.source.stage });
  return { id: p.id, memory: m };
}
