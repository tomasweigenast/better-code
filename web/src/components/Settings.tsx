import { useEffect, useMemo, useState } from "react";
import { settings } from "../api";
import type { GlobalSettings, PromptSetting, TelegramSettings } from "../types";
import { Backends } from "./settings/Backends";
import { StatusLine, useLoad, useSave } from "./settings/controls";
import { Projects } from "./settings/Projects";

export const SETTINGS_TABS = ["general", "prompts", "projects", "backends", "telegram"] as const;
export type SettingsTab = (typeof SETTINGS_TABS)[number];

const TAB_LABEL: Record<SettingsTab, string> = {
  general: "General",
  prompts: "Prompts",
  projects: "Projects",
  backends: "Backends",
  telegram: "Telegram",
};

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

function General() {
  const { data, error } = useLoad<GlobalSettings>(settings.global);
  const [cfg, setCfg] = useState<GlobalSettings["config"] | null>(null);
  const save = useSave();
  useEffect(() => {
    if (data) setCfg(data.config);
  }, [data]);
  if (error) return <p className="error">{error}</p>;
  if (!data || !cfg) return <p className="muted">Loading…</p>;
  const form = cfg.dashboard;
  const changed = form.port !== data.running.port || form.bind !== data.running.bind || form.enabled !== data.running.enabled;
  const edit = (f: Partial<typeof form>) => {
    setCfg({ ...cfg, dashboard: { ...form, ...f } });
    save.setStatus(null);
  };
  const editCfg = (f: Partial<typeof cfg>) => {
    setCfg({ ...cfg, ...f });
    save.setStatus(null);
  };
  return (
    <>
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
      </section>
      <section className="set-card">
        <h2>Stalled agents</h2>
        <p className="muted">
          A headless agent (plan stage, review, tests) that writes nothing for the idle time, or reports a usage limit, is stopped.
          Backends can override the idle time with <code>idle_timeout</code> in backends.yml.
        </p>
        <div className="set-row">
          <label className="field">
            <span>When an agent stalls</span>
            <select value={cfg.on_agent_stall || "ask"} onChange={(e) => editCfg({ on_agent_stall: e.target.value as GlobalSettings["config"]["on_agent_stall"] })}>
              <option value="ask">Pause and ask which agent takes over</option>
              <option value="fallback">Hand the work to the backend's fallback</option>
              <option value="fail">Fail the run</option>
            </select>
          </label>
          <label className="field">
            <span>Idle minutes (0: 15, negative: never)</span>
            <input type="number" value={cfg.agent_idle_minutes ?? 0} onChange={(e) => editCfg({ agent_idle_minutes: Number(e.target.value) })} />
          </label>
        </div>
      </section>
      <div className="set-actions">
        <button className="btn primary" disabled={save.busy} onClick={() => save.run(() => settings.saveGlobal(cfg))}>Save</button>
        <StatusLine status={save.status} />
      </div>
    </>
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
