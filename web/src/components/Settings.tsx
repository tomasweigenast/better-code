import { useEffect, useMemo, useState } from "react";
import { Cpu, FolderGit2, MessageSquareText, Send, SlidersHorizontal, type LucideIcon } from "lucide-react";
import { settings } from "../api";
import type { GlobalSettings, PromptSetting, TelegramSettings } from "../types";
import { Backends } from "./settings/Backends";
import { MemoryCard } from "./memory/MemoryCard";
import { Projects } from "./settings/Projects";
import { Button, Card, Field, Input, Select, StatusLine, Switch, Textarea, Badge, EmptyState, cx, useLoad, useSave } from "../ui";

export const SETTINGS_TABS = ["general", "prompts", "projects", "backends", "telegram"] as const;
export type SettingsTab = (typeof SETTINGS_TABS)[number];

const TABS: Record<SettingsTab, { label: string; icon: LucideIcon; help: string }> = {
  general: { label: "General", icon: SlidersHorizontal, help: "The dashboard server and how stalled agents are handled." },
  prompts: { label: "Prompts", icon: MessageSquareText, help: "The templates bc sends to Claude and to the agents it runs." },
  projects: { label: "Projects", icon: FolderGit2, help: "What bc does after each turn in a project: checks, approval and what comes next." },
  backends: { label: "Backends", icon: Cpu, help: "The CLIs that can run agents besides claude." },
  telegram: { label: "Telegram", icon: Send, help: "The bot that lets you answer and approve from your phone." },
};

// Settings is the settings area: a section list on the left, one screen at a
// time on the right, each screen under a page header that says what it holds.
export function Settings({ tab, onTab }: { tab: SettingsTab; onTab: (t: SettingsTab) => void }) {
  const cur = TABS[tab];
  return (
    <div className="settings">
      <header className="settings-head">
        <h1>Settings</h1>
        <p className="muted">Everything bc reads from <code>~/.better-code</code>. Changes are validated before they are saved.</p>
      </header>
      <div className="settings-layout">
        <nav className="settings-nav" aria-label="Settings sections">
          {SETTINGS_TABS.map((t) => {
            const Icon = TABS[t].icon;
            return (
              <button key={t} className={cx("settings-link", t === tab && "on")} aria-current={t === tab ? "page" : undefined} onClick={() => onTab(t)}>
                <Icon size={15} aria-hidden />
                <span>{TABS[t].label}</span>
              </button>
            );
          })}
        </nav>
        <div className="settings-main">
          <div className="settings-title">
            <h2>{cur.label}</h2>
            <p className="muted">{cur.help}</p>
          </div>
          {tab === "general" && <General />}
          {tab === "prompts" && <Prompts />}
          {tab === "projects" && <Projects />}
          {tab === "backends" && <Backends />}
          {tab === "telegram" && <Telegram />}
        </div>
      </div>
    </div>
  );
}

function Loading() {
  return <p className="muted settings-loading" role="status">Loading…</p>;
}

function LoadError({ error }: { error: string }) {
  return <EmptyState tone="error" compact title="Could not load these settings" description={error} />;
}

function General() {
  const { data, error, reload } = useLoad<GlobalSettings>(settings.global);
  const [cfg, setCfg] = useState<GlobalSettings["config"] | null>(null);
  const save = useSave();
  useEffect(() => {
    if (data) setCfg(data.config);
  }, [data]);
  if (error) return <LoadError error={error} />;
  if (!data || !cfg) return <Loading />;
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
    <div className="settings-cards">
      <Card title="Dashboard" actions={changed ? <Badge tone="warn">Restart needed</Badge> : undefined}>
        <p className="muted small">Stored in <code>{data.path}</code>.</p>
        <Switch checked={form.enabled} onCheckedChange={(v) => edit({ enabled: v })} label="Serve the dashboard from the daemon"
          description="Turn off to run the daemon without a web page; the CLI still works." />
        <div className="form-grid">
          <Field label="Port">
            {({ id, describedBy }) => (
              <Input id={id} aria-describedby={describedBy} type="number" min={1} max={65535} value={form.port} mono
                onChange={(e) => edit({ port: Number(e.target.value) })} />
            )}
          </Field>
          <Field label="Bind address" hint="127.0.0.1 keeps it on this machine.">
            {({ id, describedBy }) => (
              <Input id={id} aria-describedby={describedBy} value={form.bind} mono spellCheck={false} onChange={(e) => edit({ bind: e.target.value })} />
            )}
          </Field>
        </div>
        {changed && <p className="note" role="status">Restart the daemon to apply these values. It is serving on {data.running.bind}:{data.running.port} now.</p>}
      </Card>

      <Card title="Stalled agents">
        <p className="muted small">
          A headless agent (plan stage, review, tests) that writes nothing for the idle time, or reports a usage limit, is stopped.
          Backends can override the idle time with <code>idle_timeout</code> in backends.yml.
        </p>
        <div className="form-grid">
          <Field label="When an agent stalls">
            {({ id, describedBy }) => (
              <Select id={id} aria-describedby={describedBy} block value={cfg.on_agent_stall || "ask"}
                onChange={(v) => editCfg({ on_agent_stall: v as GlobalSettings["config"]["on_agent_stall"] })} options={[
                  { value: "ask", label: "Pause and ask which agent takes over" },
                  { value: "fallback", label: "Hand the work to the backend's fallback" },
                  { value: "fail", label: "Fail the run" },
                ]} />
            )}
          </Field>
          <Field label="Idle minutes" hint="0 uses 15; a negative value never stops an agent for being idle.">
            {({ id, describedBy }) => (
              <Input id={id} aria-describedby={describedBy} type="number" value={cfg.agent_idle_minutes ?? 0}
                onChange={(e) => editCfg({ agent_idle_minutes: Number(e.target.value) })} />
            )}
          </Field>
        </div>
      </Card>

      <Card title="Plan hand off">
        <p className="muted small">
          A finished plan hands its last steps (merge, tests, clean up) to the session that sent it. When that session is closed,
          or the plan was sent from outside one, bc opens a new session in the project and closes it once the steps are done.
        </p>
        <div className="form-grid">
          <Field label="Model of the new session" hint="Empty uses sonnet. Write none to be asked instead.">
            {({ id, describedBy }) => (
              <Input id={id} aria-describedby={describedBy} value={cfg.handoff_model ?? ""} placeholder="sonnet" mono spellCheck={false}
                onChange={(e) => editCfg({ handoff_model: e.target.value.trim() })} />
            )}
          </Field>
        </div>
      </Card>

      <MemoryCard onChanged={reload} />

      <div className="savebar">
        <Button variant="primary" busy={save.busy} onClick={() => save.run(() => settings.saveGlobal(cfg))}>Save changes</Button>
        <StatusLine status={save.status} />
      </div>
    </div>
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
  // Keys outside the known groups still get listed, under "Other".
  const known = (p: PromptSetting) => GROUPS.some(([prefix]) => p.key.startsWith(prefix));
  const ordered = [...GROUPS.flatMap(([prefix]) => list.filter((p) => p.key.startsWith(prefix))), ...list.filter((p) => !known(p))];
  const cur: PromptSetting | undefined = list.find((p) => p.key === key) ?? ordered[0];
  useEffect(() => {
    if (cur) setText(cur.value);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cur?.key, cur?.value]);
  if (error) return <LoadError error={error} />;
  if (!data) return <Loading />;
  if (!cur) return <EmptyState compact title="No prompts" description="bc has no prompt templates to show." />;
  const dirty = text !== cur.value;
  const pick = (k: string) => {
    if (dirty && !window.confirm("Discard your unsaved changes to this prompt?")) return;
    setKey(k);
    save.setStatus(null);
  };
  return (
    <div className="prompts">
      <nav className="prompt-list" aria-label="Prompts">
        {GROUPS.filter(([prefix]) => list.some((p) => p.key.startsWith(prefix))).map(([prefix, label]) => (
          <div key={prefix} className="prompt-group">
            <h3 className="prompt-group-title">{label}</h3>
            {list.filter((p) => p.key.startsWith(prefix)).map((p) => (
              <button key={p.key} className={cx("prompt-item", p.key === cur.key && "current")} aria-current={p.key === cur.key ? "true" : undefined} onClick={() => pick(p.key)}>
                <span className="mono">{p.key.slice(prefix.length)}</span>
                {p.custom && <Badge tone="accent">Custom</Badge>}
              </button>
            ))}
          </div>
        ))}
        {list.some((p) => !known(p)) && (
          <div className="prompt-group">
            <h3 className="prompt-group-title">Other</h3>
            {list.filter((p) => !known(p)).map((p) => (
              <button key={p.key} className={cx("prompt-item", p.key === cur.key && "current")} aria-current={p.key === cur.key ? "true" : undefined} onClick={() => pick(p.key)}>
                <span className="mono">{p.key}</span>
                {p.custom && <Badge tone="accent">Custom</Badge>}
              </button>
            ))}
          </div>
        )}
      </nav>
      <Card className="prompt-edit" title={<span className="mono">{cur.key}</span>}>
        <p className="muted small">{cur.description}</p>
        <p className="vars">
          {cur.vars?.length ? <>Fields you can use: {cur.vars.map((v) => <code key={v}>{`{{.${v}}}`}</code>)}</> : "This prompt has no fields."}
        </p>
        <Textarea mono className="code-area" value={text} spellCheck={false} rows={14}
          onChange={(e) => { setText(e.target.value); save.setStatus(null); }} aria-label={`Template for ${cur.key}`} />
        <div className="savebar">
          <Button variant="primary" disabled={!dirty} busy={save.busy}
            onClick={() => save.run(async () => { await settings.savePrompt(cur.key, text); await reload(); })}>Save</Button>
          {dirty && <Button variant="ghost" onClick={() => setText(cur.value)}>Discard changes</Button>}
          {cur.custom && (
            <Button variant="danger-ghost" disabled={save.busy}
              onClick={() => save.run(async () => { await settings.resetPrompt(cur.key); await reload(); }, "Default restored")}>Restore default</Button>
          )}
          <StatusLine status={save.status} />
        </div>
        <p className="muted small">Saved to <code>{data.path}</code>. Running agents pick it up on their next prompt.</p>
      </Card>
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
  if (error) return <LoadError error={error} />;
  if (!data) return <Loading />;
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
    <div className="settings-cards">
      <Card title="Bot" actions={<Badge tone={data.token_set ? "done" : "neutral"}>{data.token_set ? "Token set" : "No token"}</Badge>}>
        <p className="muted small">Stored in <code>{data.path}</code>. The token is never shown again after saving.</p>
        {data.from_env && <p className="note" role="status">BC_TELEGRAM_TOKEN is set in the daemon's environment and overrides this file.</p>}
        <div className="form-grid">
          <Field label={data.token_set ? "Bot token (leave empty to keep it)" : "Bot token (from @BotFather)"}>
            {({ id, describedBy }) => (
              <Input id={id} aria-describedby={describedBy} type="password" value={token} autoComplete="off" spellCheck={false} mono
                placeholder={data.token_set ? "Keep the current token" : "123456:ABC…"}
                onChange={(e) => { setToken(e.target.value); save.setStatus(null); }} />
            )}
          </Field>
          <Field label="Allowed user ids" hint="Comma or space separated. Only these users can talk to the bot.">
            {({ id, describedBy }) => (
              <Input id={id} aria-describedby={describedBy} value={users} spellCheck={false} mono
                onChange={(e) => { setUsers(e.target.value); save.setStatus(null); }} />
            )}
          </Field>
        </div>
      </Card>
      <div className="savebar">
        <Button variant="primary" busy={save.busy} onClick={submit}>Save changes</Button>
        <StatusLine status={save.status} />
      </div>
    </div>
  );
}
