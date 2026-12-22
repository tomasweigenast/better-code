// Dev-only API for the Vite dev server when BC_FIXTURES=1. It answers every
// /api request itself, so nothing is proxied to a real daemon. Unknown
// routes get a 404 instead of falling through.
import type { Plugin } from "vite";
import type { Agent, Snapshot } from "../../src/types";
import {
  backendInfo, buildSnapshot, consoleText, initialSettings, projectSettings, SCENARIOS, transcriptLines,
  type Scenario,
} from "./data";
import { memDrain, memPending, memRoute } from "./memory";

// Minimal request/response shapes; the Vite middleware stack passes Node objects.
interface Req {
  url?: string;
  method?: string;
  headers: Record<string, string | string[] | undefined>;
  on(ev: "data", cb: (chunk: Buffer | string) => void): void;
  on(ev: "end" | "close", cb: () => void): void;
}
interface Res {
  statusCode: number;
  setHeader(k: string, v: string): void;
  end(body?: string): void;
  write(chunk: string): boolean;
}
type Buffer = { toString(): string };

interface State {
  snap: Snapshot;
  settings: ReturnType<typeof initialSettings>;
  projects: ReturnType<typeof projectSettings>;
  scenario: Scenario;
}

const states = new Map<Scenario, State>();

function stateFor(s: Scenario): State {
  let st = states.get(s);
  if (!st) {
    const snap = buildSnapshot(s);
    st = { snap, settings: initialSettings(), projects: projectSettings(snap), scenario: s };
    states.set(s, st);
  }
  return st;
}

// base64 of the UTF-8 bytes: the stream clients decode with atob().
function b64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let bin = "";
  for (const x of bytes) bin += String.fromCharCode(x);
  return btoa(bin);
}

function send(res: Res, status: number, body: unknown) {
  res.statusCode = status;
  res.setHeader("Content-Type", "application/json");
  res.end(JSON.stringify(body));
}

function readBody(req: Req): Promise<string> {
  return new Promise((resolve) => {
    let data = "";
    req.on("data", (c) => { data += String(c); });
    req.on("end", () => resolve(data));
  });
}

function cookieScenario(req: Req, fallback: Scenario): Scenario {
  const m = /(?:^|;\s*)bc_fixture=([a-z-]+)/.exec(String(req.headers.cookie ?? ""));
  const v = m?.[1] as Scenario | undefined;
  return v && (SCENARIOS as readonly string[]).includes(v) ? v : fallback;
}

function findAgent(snap: Snapshot, id: string): Agent | undefined {
  for (const p of snap.projects) {
    const a = p.agents.find((x) => x.id === id);
    if (a) return a;
  }
  return undefined;
}

function sse(res: Res, req: Req, first: () => string | null, every: number, tick: () => string | null) {
  res.statusCode = 200;
  res.setHeader("Content-Type", "text/event-stream");
  res.setHeader("Cache-Control", "no-cache");
  res.setHeader("Connection", "keep-alive");
  const head = first();
  if (head) res.write(head);
  const t = setInterval(() => {
    const chunk = tick();
    if (chunk) res.write(chunk);
  }, every);
  req.on("close", () => clearInterval(t));
}

const EVENTS = [
  { name: "bc.ask", payload: { text: "Question from the orchestrator" } },
  { name: "bc.plan", payload: { text: "Stage finished" } },
  { name: "bc.delegate", payload: { text: "Delegated tests run" } },
];

export function fixtureServer(opts: { scenario: string }): Plugin {
  const fallback = (SCENARIOS as readonly string[]).includes(opts.scenario) ? (opts.scenario as Scenario) : "default";
  let tickN = 0;

  const handle = async (req: Req, res: Res, next: () => void) => {
    const url = new URL(req.url ?? "/", "http://fixture.local");
    const path = url.pathname;
    const method = (req.method ?? "GET").toUpperCase();

    // Scenario selection: /__fixtures lists them; /__fixtures?set=NAME sets a cookie and goes home.
    if (path === "/__fixtures") {
      const set = url.searchParams.get("set");
      if (set && (SCENARIOS as readonly string[]).includes(set)) {
        res.statusCode = 302;
        res.setHeader("Set-Cookie", `bc_fixture=${set}; Path=/; SameSite=Strict`);
        res.setHeader("Location", "/");
        res.end("");
        return;
      }
      const list = SCENARIOS.map((s) => `<li><a href="/__fixtures?set=${s}">${s}</a></li>`).join("");
      res.setHeader("Content-Type", "text/html");
      res.end(`<!doctype html><meta charset="utf-8"><title>fixtures</title><body style="font-family:sans-serif"><h1>Fixture scenarios</h1><ul>${list}</ul><p><a href="/dev/gallery.html">Component gallery</a></p>`);
      return;
    }
    if (!path.startsWith("/api/")) return next();

    const st = stateFor(cookieScenario(req, fallback));
    const snap = st.snap;

    if (path === "/api/snapshot" && method === "GET") {
      if (st.scenario === "error") return send(res, 500, { error: "fixture: daemon not reachable" });
      return send(res, 200, { ...snap, memory_pending: memPending(st.scenario) });
    }
    if (path === "/api/events") {
      // Memory events go out as soon as the simulation makes them; the other
      // fixture events keep their slower rhythm (every sixth tick).
      return sse(res, req, () => "event: hello\ndata: {}\n\n", 1000, () => {
        const m = memDrain(st.scenario);
        if (m) return `data: ${JSON.stringify({ time: m.time, session_id: "", name: "bc.memory", payload: m })}\n\n`;
        if (++tickN % 6 !== 0) return null;
        const e = EVENTS[(tickN / 6) % EVENTS.length | 0];
        return `data: ${JSON.stringify({ time: new Date().toISOString(), session_id: "", name: e.name, payload: e.payload })}\n\n`;
      });
    }
    if (path.startsWith("/api/memory")) {
      const raw = method === "GET" ? "" : await readBody(req);
      const [code, out] = await memRoute(st.scenario, method, path, url, raw ? JSON.parse(raw) : {});
      return send(res, code, out);
    }
    const stream = /^\/api\/sessions\/([^/]+)\/stream$/.exec(path);
    if (stream && method === "GET") {
      const a = findAgent(snap, decodeURIComponent(stream[1]));
      if (!a) return send(res, 404, { error: "no such session" });
      const isTranscript = a.kind !== "session";
      const lines = isTranscript ? transcriptLines(a.id, a.id.includes("parsing") || st.scenario === "running") : [];
      const first = () => {
        const body = isTranscript ? lines.join("\n") + "\n" : consoleText(a.name ?? a.id);
        return `event: data\ndata: ${b64(body)}\n\n`;
      };
      return sse(res, req, first, 4000, () => {
        if (!a.running) return "event: exit\ndata: {}\n\n";
        const line = isTranscript
          ? JSON.stringify({ kind: "agent", step: "executor", text: `still working (${new Date().toLocaleTimeString()})` }) + "\n"
          : `\u001b[90m${new Date().toLocaleTimeString()} tick\u001b[0m\r\n`;
        return `event: data\ndata: ${b64(line)}\n\n`;
      });
    }

    const s = st.settings;
    if (path === "/api/settings/global" && method === "GET") return send(res, 200, { config: s.global.config, path: s.global.path, running: s.global.running });
    if (path === "/api/settings/global" && method === "PUT") { s.global.config = JSON.parse(await readBody(req)); return send(res, 200, {}); }
    if (path === "/api/settings/prompts" && method === "GET") return send(res, 200, { prompts: s.prompts, path: "~/.better-code/prompts.yml" });
    const prompt = /^\/api\/settings\/prompts\/(.+)$/.exec(path);
    if (prompt) {
      const key = decodeURIComponent(prompt[1]);
      const p = s.prompts.find((x) => x.key === key);
      if (!p) return send(res, 404, { error: "unknown prompt" });
      if (method === "PUT") { p.value = JSON.parse(await readBody(req)).text; p.custom = p.value !== p.default; }
      if (method === "DELETE") { p.value = p.default; p.custom = false; }
      return send(res, 200, {});
    }
    if (path === "/api/settings/projects" && method === "GET") return send(res, 200, { projects: st.projects });
    if (path === "/api/settings/projects" && method === "PUT") {
      const body = JSON.parse(await readBody(req)) as { root: string; config: unknown };
      const p = st.projects.find((x) => x.root === body.root);
      if (p) p.config = body.config as typeof p.config;
      return send(res, 200, {});
    }
    if (path === "/api/settings/projects" && method === "DELETE") return send(res, 200, {});
    if (path === "/api/settings/backends" && method === "GET") return send(res, 200, { ...s.backends, scope: url.searchParams.get("scope") ?? "" });
    if (path === "/api/settings/backends" && method === "PUT") return send(res, 200, {});
    if (path === "/api/settings/telegram" && method === "GET") return send(res, 200, s.telegram);
    if (path === "/api/settings/telegram" && method === "PUT") {
      const body = JSON.parse(await readBody(req)) as { users: number[]; token: string };
      s.telegram = { ...s.telegram, users: body.users, token_set: body.token !== "" || s.telegram.token_set };
      return send(res, 200, {});
    }
    if (path === "/api/backends" && method === "GET") return send(res, 200, { backends: backendInfo() });

    // Everything else is an action (POST/PUT/DELETE): accept it and say so.
    if (method !== "GET") {
      await readBody(req);
      return send(res, 200, { message: `fixture: ${method} ${path} accepted (nothing was run)`, id: "fixture-new" });
    }
    return send(res, 404, { error: `fixture: no handler for GET ${path}` });
  };

  return {
    name: "bc-fixtures",
    apply: "serve",
    configureServer(server) {
      server.middlewares.use(handle as never);
    },
  };
}
