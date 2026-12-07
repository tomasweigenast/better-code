import type { Snapshot } from "./types";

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

export const api = {
  snapshot: async (): Promise<Snapshot> => {
    const res = await fetch("/api/snapshot");
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.json();
  },
  newSession: (dir: string, command: string[] | undefined) => post("/api/sessions", { dir, command }),
  input: (id: string, data: string) => post(`/api/sessions/${id}/input`, data, true),
  send: (id: string, text: string, enter: boolean) => post(`/api/sessions/${id}/send`, { text, enter }),
  resize: (id: string, rows: number, cols: number) => post(`/api/sessions/${id}/resize`, { rows, cols }),
  kill: (id: string) => post(`/api/sessions/${id}/kill`),
  workflow: (id: string, action: string, text = "") => post(`/api/sessions/${id}/workflow`, { action, text }),
  plan: (id: string, action: string, stage = "", text = "") => post(`/api/plans/${id}/${action}`, { stage, text }),
};
