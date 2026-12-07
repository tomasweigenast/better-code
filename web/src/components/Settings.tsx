import { useEffect, useMemo, useState, type ReactNode } from "react";
import { settings } from "../api";
import type { FileSettings, GlobalSettings, ProjectSettings, PromptSetting, TelegramSettings } from "../types";

export const SETTINGS_TABS = ["general", "prompts", "projects", "backends", "telegram"] as const;
export type SettingsTab = (typeof SETTINGS_TABS)[number];

const TAB_LABEL: Record<SettingsTab, string> = {
  general: "General",
  prompts: "Prompts",
  projects: "Projects",
  backends: "Backends",
  telegram: "Telegram",
};

type Status = { ok: boolean; text: string } | null;

function errText(e: unknown) {
  return e instanceof Error ? e.message : String(e);
}

// useSave runs a save, keeping its result message until the next edit.
function useSave() {
  const [status, setStatus] = useState<Status>(null);
  const [busy, setBusy] = useState(false);
  const run = async (f: () => Promise<void>, done = "Saved") => {
    setBusy(true);
    setStatus(null);
    try {
      await f();
      setStatus({ ok: true, text: done });
    } catch (e) {
      setStatus({ ok: false, text: errText(e) });
    } finally {
      setBusy(false);
    }
  };
  return { status, setStatus, busy, run };
}

function StatusLine({ status }: { status: Status }) {
  if (!status) return null;
  return <p className={status.ok ? "save-ok" : "error"} role="status">{status.text}</p>;
}

export function Settings({ tab, onTab }: { tab: SettingsTab; onTab: (t: SettingsTab) => void }) {
  return (
    <div className="settings">
      <header className="phead">
        <div>
          <h1>Settings</h1>
          <p className="muted">Everything bc reads from <code>~/.better-code</code>. Changes are validated before saving.</p>
        </div>
      </header>
      <nav className="tabs" aria-label="Settings sections">
        {SETTINGS_TABS.map((t) => (
          <button key={t} className={t === tab ? "on" : ""} aria-current={t === tab ? "page" : undefined} onClick={() => onTab(t)}>
            {TAB_LABEL[t]}
          </button>
        ))}
      </nav>
      {tab === "general" && <General />}
      {tab === "prompts" && <Prompts />}
      {tab === "projects" && <Projects />}
      {tab === "backends" && <Backends />}
      {tab === "telegram" && <Telegram />}
    </div>
  );
}

function useLoad<T>(load: () => Promise<T>, deps: unknown[] = []) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const reload = () => load().then(setData, (e) => setError(errText(e)));
  useEffect(() => {
    reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
  return { data, error, reload };
}

function General() {
  const { data, error } = useLoad<GlobalSettings>(settings.global);
  const [form, setForm] = useState<GlobalSettings["config"]["dashboard"] | null>(null);
  const save = useSave();
  useEffect(() => {
    if (data) setForm(data.config.dashboard);
  }, [data]);
  if (error) return <p className="error">{error}</p>;
  if (!data || !form) return <p className="muted">Loading…</p>;
  const changed = form.port !== data.running.port || form.bind !== data.running.bind || form.enabled !== data.running.enabled;
  const edit = (f: Partial<typeof form>) => {
    setForm({ ...form, ...f });
    save.setStatus(null);
  };
  return (
    <section className="set-card">
      <h2>Dashboard</h2>
      <p className="muted">Stored in <code>{data.path}</code>.</p>
      <label className="toggle">
        <input type="checkbox" checked={form.enabled} onChange={(e) => edit({ enabled: e.target.checked })} />
        <span>Serve the dashboard from the daemon</span>
      </label>
      <div className="set-row">
        <label className="field">
          <span>Port</span>
          <input type="number" min={1} max={65535} value={form.port} onChange={(e) => edit({ port: Number(e.target.value) })} />
        </label>
        <label className="field">
          <span>Bind address</span>
          <input value={form.bind} onChange={(e) => edit({ bind: e.target.value })} spellCheck={false} />
        </label>
      </div>
      {changed && <p className="note">Restart the daemon to apply these values. It is serving on {data.running.bind}:{data.running.port} now.</p>}
      <div className="set-actions">
        <button className="btn primary" disabled={save.busy} onClick={() => save.run(() => settings.saveGlobal({ dashboard: form }))}>Save</button>
        <StatusLine status={save.status} />
      </div>
    </section>
  );
}

const GROUPS: [string, string][] = [
  ["role.", "Agent roles"],
  ["workflow.", "Workflow"],
  ["plan.", "Plans"],
  ["hooks.", "Hook messages"],
];

function Prompts() {
  const { data, error, reload } = useLoad(settings.prompts);
  const [key, setKey] = useState<string | null>(null);
  const [text, setText] = useState("");
  const save = useSave();
  const list = data?.prompts ?? [];
  const ordered = GROUPS.flatMap(([prefix]) => list.filter((p) => p.key.startsWith(prefix)));
  const cur: PromptSetting | undefined = list.find((p) => p.key === key) ?? ordered[0];
  useEffect(() => {
    if (cur) setText(cur.value);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cur?.key, cur?.value]);
  if (error) return <p className="error">{error}</p>;
  if (!data || !cur) return <p className="muted">Loading…</p>;
  const dirty = text !== cur.value;
  const pick = (k: string) => {
    if (dirty && !window.confirm("Discard your unsaved changes to this prompt?")) return;
    setKey(k);
    save.setStatus(null);
  };
  return (
    <div className="prompts">
      <nav className="prompt-list" aria-label="Prompts">
        {GROUPS.map(([prefix, label]) => (
          <div key={prefix}>
            <h3 className="side-title">{label}</h3>
            {list.filter((p) => p.key.startsWith(prefix)).map((p) => (
              <button key={p.key} className={`prompt-item ${p.key === cur.key ? "current" : ""}`} onClick={() => pick(p.key)}>
                <span className="mono">{p.key.slice(prefix.length)}</span>
                {p.custom && <span className="badge">Custom</span>}
              </button>
            ))}
          </div>
        ))}
      </nav>
      <section className="set-card prompt-edit">
        <h2 className="mono">{cur.key}</h2>
        <p className="muted">{cur.description}</p>
        <p className="vars">
          {cur.vars?.length ? <>Fields you can use: {cur.vars.map((v) => <code key={v}>{`{{.${v}}}`}</code>)}</> : "This prompt has no fields."}
        </p>
        <textarea className="code" value={text} spellCheck={false} rows={14}
          onChange={(e) => { setText(e.target.value); save.setStatus(null); }} aria-label={`Template for ${cur.key}`} />
        <div className="set-actions">
          <button className="btn primary" disabled={!dirty || save.busy}
            onClick={() => save.run(async () => { await settings.savePrompt(cur.key, text); await reload(); })}>Save</button>
          {dirty && <button className="btn ghost" onClick={() => setText(cur.value)}>Discard changes</button>}
          {cur.custom && (
            <button className="btn ghost" disabled={save.busy}
              onClick={() => save.run(async () => { await settings.resetPrompt(cur.key); await reload(); }, "Default restored")}>Restore default</button>
          )}
          <StatusLine status={save.status} />
        </div>
        <p className="muted small">Saved to <code>{data.path}</code>. Running agents pick it up on their next prompt.</p>
      </section>
    </div>
  );
}

function YamlEditor({ file, onSave, children }: { file: FileSettings; onSave: (yaml: string) => Promise<void>; children?: ReactNode }) {
  const [text, setText] = useState(file.yaml);
  const save = useSave();
  useEffect(() => setText(file.yaml), [file.yaml, file.path]);
  return (
    <section className="set-card">
      {children}
      <textarea className="code" value={text} spellCheck={false} rows={20}
        onChange={(e) => { setText(e.target.value); save.setStatus(null); }} aria-label={`Contents of ${file.path}`} />
      <div className="set-actions">
        <button className="btn primary" disabled={text === file.yaml || save.busy} onClick={() => save.run(() => onSave(text))}>Save</button>
        {text !== file.yaml && <button className="btn ghost" onClick={() => setText(file.yaml)}>Discard changes</button>}
        <StatusLine status={save.status} />
      </div>
    </section>
  );
}

function Projects() {
  const { data, error, reload } = useLoad(settings.projects);
  const [root, setRoot] = useState<string | null>(null);
  const list = data?.projects ?? [];
  const cur: ProjectSettings | undefined = list.find((p) => p.root === root) ?? list[0];
  if (error) return <p className="error">{error}</p>;
  if (!data) return <p className="muted">Loading…</p>;
  if (!cur) return <p className="muted">No projects yet. A project shows up here after its first <code>bc run</code> or <code>bc config</code>.</p>;
  return (
    <YamlEditor file={{ path: cur.path, yaml: cur.yaml }} onSave={async (y) => { await settings.saveProject(cur.root, y); await reload(); }}>
      <div className="set-row">
        <label className="field grow">
          <span>Project</span>
          <select value={cur.root} onChange={(e) => setRoot(e.target.value)}>
            {list.map((p) => <option key={p.root} value={p.root}>{p.name} ({p.root})</option>)}
          </select>
        </label>
      </div>
      <p className="muted">
        Workflow config: pipeline, approval, commit prompt, checks and read guard. {cur.stored
          ? <>Stored in <code>{cur.path}</code>.</>
          : "Not saved yet: these are the defaults. Saving creates the file."}
      </p>
    </YamlEditor>
  );
}

function Backends() {
  const { data, error, reload } = useLoad(settings.backends);
  if (error) return <p className="error">{error}</p>;
  if (!data) return <p className="muted">Loading…</p>;
  return (
    <YamlEditor file={data} onSave={async (y) => { await settings.saveBackends(y); await reload(); }}>
      <h2>Delegate backends</h2>
      <p className="muted">CLI backends for <code>bc delegate</code>, workflow checks and headless plan stages. Stored in <code>{data.path}</code>.</p>
    </YamlEditor>
  );
}

function Telegram() {
  const { data, error, reload } = useLoad<TelegramSettings>(settings.telegram);
  const [users, setUsers] = useState("");
  const [token, setToken] = useState("");
  const save = useSave();
  useEffect(() => {
    if (data) setUsers(data.users.join(", "));
  }, [data]);
  const parsed = useMemo(() => users.split(/[\s,]+/).filter(Boolean), [users]);
  if (error) return <p className="error">{error}</p>;
  if (!data) return <p className="muted">Loading…</p>;
  const submit = () => save.run(async () => {
    const ids = parsed.map((u) => {
      const n = Number(u);
      if (!Number.isInteger(n) || n <= 0) throw new Error(`"${u}" is not a Telegram user id`);
      return n;
    });
    await settings.saveTelegram(ids, token);
    setToken("");
    await reload();
  }, "Saved. Restart the daemon to apply.");
  return (
    <section className="set-card">
      <h2>Telegram bot</h2>
      <p className="muted">Stored in <code>{data.path}</code>. The token is never shown again after saving.</p>
      {data.from_env && <p className="note">BC_TELEGRAM_TOKEN is set in the daemon's environment and overrides this file.</p>}
      <label className="field">
        <span>Bot token {data.token_set ? "(set; leave empty to keep it)" : "(from @BotFather)"}</span>
        <input type="password" value={token} autoComplete="off" spellCheck={false}
          placeholder={data.token_set ? "Keep the current token" : "123456:ABC…"}
          onChange={(e) => { setToken(e.target.value); save.setStatus(null); }} />
      </label>
      <label className="field">
        <span>Allowed user ids (comma separated)</span>
        <input value={users} spellCheck={false} onChange={(e) => { setUsers(e.target.value); save.setStatus(null); }} />
      </label>
      <div className="set-actions">
        <button className="btn primary" disabled={save.busy} onClick={submit}>Save</button>
        <StatusLine status={save.status} />
      </div>
    </section>
  );
}
