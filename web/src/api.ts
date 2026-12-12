import type { BackendInfo, BackendsSettings, ExecSpec, GlobalSettings, ProjectConfig, ProjectSettings, PromptSetting, Reply, Snapshot, StageEdit, TelegramSettings } from "./types";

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
};
