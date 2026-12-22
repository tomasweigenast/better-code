import type {
  ApproveResult, BackendInfo, BackendsSettings, ExecSpec, GlobalSettings, Memory, MemoryDraft, MemoryEvent, MemoryList, MemoryStatus, Proposal, ProposalEdit,
  ProjectConfig, ProjectSettings, PromptSetting, Reply, Snapshot, StageEdit, TelegramSettings,
} from "./types";

async function post(path: string, body?: unknown, raw = false): Promise<{ message?: string; id?: string }> {
  const res = await fetch(path, {
    method: "POST",
    headers: { "X-BC": "1", "Content-Type": raw ? "application/octet-stream" : "application/json" },
    body: raw ? (body as string) : JSON.stringify(body ?? {}),
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error ?? `HTTP ${res.status}`);
  return data;
}

async function get<T>(path: string): Promise<T> {
  const res = await fetch(path);
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error ?? `HTTP ${res.status}`);
  return data as T;
}

async function write(method: "PUT" | "DELETE", path: string, body?: unknown): Promise<void> {
  const res = await fetch(path, {
    method,
    headers: { "X-BC": "1", "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error ?? `HTTP ${res.status}`);
}

export const settings = {
  global: () => get<GlobalSettings>("/api/settings/global"),
  saveGlobal: (config: GlobalSettings["config"]) => write("PUT", "/api/settings/global", config),
  prompts: () => get<{ prompts: PromptSetting[]; path: string }>("/api/settings/prompts"),
  savePrompt: (key: string, text: string) => write("PUT", `/api/settings/prompts/${encodeURIComponent(key)}`, { text }),
  resetPrompt: (key: string) => write("DELETE", `/api/settings/prompts/${encodeURIComponent(key)}`),
  projects: () => get<{ projects: ProjectSettings[] }>("/api/settings/projects"),
  saveProject: (root: string, config: ProjectConfig) => write("PUT", "/api/settings/projects", { root, config }),
  resetProject: (root: string) => write("DELETE", `/api/settings/projects?root=${encodeURIComponent(root)}`),
  backends: (scope: string) => get<BackendsSettings>(`/api/settings/backends?scope=${encodeURIComponent(scope)}`),
  saveBackends: (scope: string, backends: Record<string, ExecSpec>) => write("PUT", "/api/settings/backends", { scope, backends }),
  telegram: () => get<TelegramSettings>("/api/settings/telegram"),
  saveTelegram: (users: number[], token: string) => write("PUT", "/api/settings/telegram", { users, token }),
};

export const api = {
  backends: (q: { plan?: string; project?: string }) =>
    get<{ backends: BackendInfo[] }>(`/api/backends?plan=${encodeURIComponent(q.plan ?? "")}&project=${encodeURIComponent(q.project ?? "")}`)
      .then((r) => r.backends),
  snapshot: async (): Promise<Snapshot> => {
    const res = await fetch("/api/snapshot");
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.json();
  },
  newSession: (dir: string, command: string[] | undefined, name = "") => post("/api/sessions", { dir, command, name }),
  rename: (id: string, name: string) => post(`/api/sessions/${id}/rename`, { name }),
  input: (id: string, data: string) => post(`/api/sessions/${id}/input`, data, true),
  send: (id: string, text: string, enter: boolean) => post(`/api/sessions/${id}/send`, { text, enter }),
  resize: (id: string, rows: number, cols: number) => post(`/api/sessions/${id}/resize`, { rows, cols }),
  kill: (id: string) => post(`/api/sessions/${id}/kill`),
  stopDelegation: (id: string) => post(`/api/delegations/${encodeURIComponent(id)}/stop`),
  switchDelegation: (id: string, to: { backend: string; model: string; effort: string }) =>
    post(`/api/delegations/${encodeURIComponent(id)}/switch`, to),
  switchStage: (plan: string, stage: string, ed: StageEdit) => post(`/api/plans/${plan}/stages/${encodeURIComponent(stage)}/switch`, ed),
  workflow: (id: string, action: string, text = "") => post(`/api/sessions/${id}/workflow`, { action, text }),
  plan: (id: string, action: string, stage = "", text = "") => post(`/api/plans/${id}/${action}`, { stage, text }),
  answer: (id: string, reply: Reply) => post(`/api/questions/${id}/answer`, reply),
  editStage: (plan: string, stage: string, ed: StageEdit) => post(`/api/plans/${plan}/stages/${encodeURIComponent(stage)}`, ed),
  editDefaults: (plan: string, ed: StageEdit) => post(`/api/plans/${plan}/defaults`, ed),
  open: (dir: string) => post("/api/open", { dir }),
  killCommand: (pid: number, since: string, command: string) => post("/api/commands/kill", { pid, since, command }),
};

// memReq sends one memory request. Errors carry the daemon's message. A
// signal aborts the request (a stale search), which rejects with AbortError.
async function memReq<T>(method: "GET" | "POST", path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const res = await fetch(path, {
    method,
    headers: method === "POST" ? { "X-BC": "1", "Content-Type": "application/json" } : undefined,
    body: method === "POST" ? JSON.stringify(body ?? {}) : undefined,
    signal,
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error ?? `HTTP ${res.status}`);
  return data as T;
}

const q = (params: Record<string, string | number | undefined>) => {
  const u = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v !== undefined && v !== "") u.set(k, String(v));
  const s = u.toString();
  return s ? `?${s}` : "";
};

export const memory = {
  status: () => memReq<MemoryStatus>("GET", "/api/memory/status"),
  enable: () => memReq<MemoryStatus>("POST", "/api/memory/enable"),
  disable: () => memReq<unknown>("POST", "/api/memory/disable"),
  /** Most recent memories, or with q the search result (method says how it was found). */
  list: (project: string, o: { q?: string; limit?: number; signal?: AbortSignal } = {}) =>
    memReq<MemoryList>("GET", `/api/memory/list${q({ project, q: o.q, limit: o.limit ?? 200 })}`, undefined, o.signal),
  activity: (project: string, limit = 100) => memReq<MemoryEvent[] | null>("GET", `/api/memory/activity${q({ project, limit })}`),
  proposals: (project: string, status = "pending") => memReq<Proposal[] | null>("GET", `/api/memory/proposals${q({ project, status })}`),
  get: (project: string, id: number, history = false) => memReq<Memory>("GET", `/api/memory/${id}${q({ project, history: history ? "1" : undefined })}`),
  add: (project: string, d: MemoryDraft) => memReq<Memory>("POST", "/api/memory", { project, ...d }),
  /** Starts an agent that analyzes the codebase and proposes memories. */
  scan: (project: string, o: { focus?: string; model?: string }) => memReq<{ agent: string }>("POST", "/api/memory/scan", { project, ...o }),
  update: (project: string, id: number, patch: Partial<MemoryDraft>) => memReq<Memory>("POST", `/api/memory/${id}/update`, { project, patch }),
  pin: (project: string, id: number, pinned: boolean) => memReq<Memory>("POST", `/api/memory/${id}/pin`, { project, pinned }),
  remove: (project: string, id: number, hard = false) => memReq<unknown>("POST", `/api/memory/${id}/delete`, { project, hard }),
  editProposal: (project: string, pid: string, edit: ProposalEdit) => memReq<Proposal>("POST", `/api/memory/proposals/${encodeURIComponent(pid)}/edit`, { project, edit }),
  approve: (project: string, pid: string) => memReq<ApproveResult[]>("POST", `/api/memory/proposals/${encodeURIComponent(pid)}/approve`, { project }),
  reject: (project: string, pid: string, reason = "") => memReq<ApproveResult[]>("POST", `/api/memory/proposals/${encodeURIComponent(pid)}/reject`, { project, reason }),
  approveMany: (project: string, ids: string[]) => memReq<ApproveResult[]>("POST", "/api/memory/proposals/approve", { project, ids }),
  /** Changes the memory settings (extract, llm_recall, backend, model); the answer is the status. */
  config: (patch: { extract?: boolean; llm_recall?: boolean; backend?: string; model?: string }) => memReq<MemoryStatus>("POST", "/api/memory/config", patch),
  rejectMany: (project: string, ids: string[], reason = "") => memReq<ApproveResult[]>("POST", "/api/memory/proposals/reject", { project, ids, reason }),
};
