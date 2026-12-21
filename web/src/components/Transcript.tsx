// Transcript shows a headless agent's run (plan stage or delegation) as a
// feed: bc's notes, what was sent to the agent, the agent's messages, and its
// commands grouped in runs (the latest few, each row expandable).
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import { duration } from "../format";
import { X } from "lucide-react";
import { stripAnsi } from "../ansi";

export type Entry = {
  time?: string;
  kind: "bc" | "phase" | "sent" | "agent" | "tool" | "result" | "output";
  step?: string;
  role?: string;
  text?: string;
  tool?: string;
  input?: string;
  id?: string;
  output?: string;
  error?: boolean;
  pid?: number; // tool: the agent process running it
};

type Cmd = { e: Entry; result?: Entry };
type Block =
  | { t: "entry"; e: Entry }
  | { t: "output"; step?: string; text: string }
  | { t: "cmds"; step?: string; cmds: Cmd[] };

const VISIBLE = 5;

function decode(b64: string): Uint8Array {
  const s = atob(b64);
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

// parseLine turns one stream line into an entry: transcript JSON, or plain
// text from logs written before transcripts existed.
function parseLine(line: string): Entry | null {
  if (line.startsWith("{")) {
    try {
      const e = JSON.parse(line) as Entry;
      if (!e || typeof e.kind !== "string") return null;
      return { ...e, text: e.text && stripAnsi(e.text), output: e.output && stripAnsi(e.output), input: e.input && stripAnsi(e.input) };
    } catch {
      return null; // a line cut by a size bound
    }
  }
  return { kind: "output", text: stripAnsi(line) + "\n" };
}

function useEntries(id: string) {
  const [entries, setEntries] = useState<Entry[]>([]);
  const [ended, setEnded] = useState(false);
  useEffect(() => {
    let es: EventSource | null = null;
    let retry: number | undefined;
    let frame: number | undefined;
    let done = false;
    let acc: Entry[] = [];
    let partial = "";
    let dec = new TextDecoder();
    const push = () => {
      frame = undefined;
      setEntries(acc.slice());
    };
    const feed = (chunk: string) => {
      const lines = (partial + chunk).split("\n");
      partial = lines.pop() ?? "";
      for (const l of lines) {
        if (!l.trim()) continue;
        const e = parseLine(l);
        if (e) acc.push(e);
      }
      if (frame === undefined) frame = requestAnimationFrame(push);
    };
    const open = () => {
      acc = [];
      partial = "";
      dec = new TextDecoder();
      setEntries([]);
      es = new EventSource(`/api/sessions/${id}/stream`);
      es.addEventListener("data", (m) => feed(dec.decode(decode((m as MessageEvent).data), { stream: true })));
      es.addEventListener("exit", () => {
        done = true;
        if (partial.trim()) feed("\n");
        setEnded(true);
        es?.close();
      });
      es.onerror = () => {
        es?.close();
        if (!done) retry = window.setTimeout(open, 2000);
      };
    };
    open();
    return () => {
      done = true;
      es?.close();
      window.clearTimeout(retry);
      if (frame !== undefined) cancelAnimationFrame(frame);
    };
  }, [id]);
  return { entries, ended };
}

// blocks folds entries into what is drawn: results join their call, runs of
// commands become one group, raw output chunks merge.
function blocks(entries: Entry[]): Block[] {
  const out: Block[] = [];
  const byId = new Map<string, Cmd>();
  for (const e of entries) {
    const last = out[out.length - 1];
    if (e.kind === "result") {
      const c = e.id ? byId.get(e.id) : undefined;
      if (c) c.result = e;
      continue;
    }
    if (e.kind === "tool") {
      const c: Cmd = { e };
      if (e.id) byId.set(e.id, c);
      if (last?.t === "cmds" && last.step === e.step) last.cmds.push(c);
      else out.push({ t: "cmds", step: e.step, cmds: [c] });
      continue;
    }
    if (e.kind === "output") {
      if (last?.t === "output" && last.step === e.step) last.text += e.text ?? "";
      else out.push({ t: "output", step: e.step, text: e.text ?? "" });
      continue;
    }
    out.push({ t: "entry", e });
  }
  return out.filter((b) => b.t !== "output" || b.text.trim());
}

const isBC = (c: Entry) => c.tool === "Bash" && /^\s*bc\s/.test(c.input ?? c.text ?? "");

function firstLines(s: string, n: number) {
  const lines = s.replace(/\s+$/, "").split("\n");
  return { head: lines.slice(0, n).join("\n"), more: lines.length > n };
}

function Step({ step }: { step?: string }) {
  return step ? <span className="tx-step">{step}</span> : null;
}

// useNow is the current time, refreshed every second while active.
function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const t = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [active]);
  return now;
}

const ms = (iso?: string) => (iso ? Date.parse(iso) || 0 : 0);

// Took is how long a command has run (live) or ran (finished, if ≥ 1s).
function Took({ c, running }: { c: Cmd; running: boolean }) {
  const now = useNow(running);
  const start = ms(c.e.time);
  if (!start) return null;
  const end = running ? now : ms(c.result?.time);
  if (!end || (!running && end - start < 1000)) return null;
  return <span className="tx-cmd-took">{duration(end - start)}</span>;
}

// KillButton kills the running command (not the agent): the agent sees it
// fail and goes on.
function KillButton({ c }: { c: Cmd }) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  if (!c.e.pid || !c.e.time) return null;
  const kill = async (ev: React.MouseEvent) => {
    ev.stopPropagation();
    setBusy(true);
    setErr("");
    try {
      await api.killCommand(c.e.pid!, c.e.time!, c.e.input || c.e.text || "");
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  };
  return (
    <>
      <button className="tx-cmd-kill" onClick={kill} disabled={busy} title="Kill this command" aria-label="Kill this command"><X size={12} aria-hidden /></button>
      {err && <span className="tx-cmd-err">{err}</span>}
    </>
  );
}

function CmdRow({ c, current, running }: { c: Cmd; current: boolean; running: boolean }) {
  const [open, setOpen] = useState(false);
  const full = c.e.input || c.e.text || c.e.tool || "";
  const label = c.e.tool && c.e.tool !== "Bash" && c.e.tool !== full ? `${c.e.tool}: ${full}` : full;
  const out = c.result?.output ?? "";
  const preview = firstLines(out, 2);
  return (
    <li className={`tx-cmd ${current ? "current" : "past"} ${isBC(c.e) ? "bc-cmd" : ""} ${c.result?.error ? "failed" : ""} ${open ? "open" : ""}`}>
      <div className="tx-cmd-head">
        <button className="tx-cmd-row" onClick={() => setOpen(!open)} aria-expanded={open}>
          <span className="tx-cmd-mark" aria-hidden>{running ? <span className="tx-spin" /> : c.result?.error ? "✗" : "›"}</span>
          <span className="tx-cmd-line">{open ? label : label.split("\n")[0]}</span>
        </button>
        <Took c={c} running={running} />
        {running && <KillButton c={c} />}
      </div>
      {out && (
        <pre className="tx-cmd-out" onClick={() => setOpen(!open)}>
          {open ? out : preview.head}
          {!open && preview.more && <span className="tx-more">…</span>}
        </pre>
      )}
    </li>
  );
}

function CmdGroup({ b, live, last, showStep }: { b: Extract<Block, { t: "cmds" }>; live: boolean; last: boolean; showStep: boolean }) {
  const [all, setAll] = useState(false);
  const hidden = all ? 0 : Math.max(0, b.cmds.length - VISIBLE);
  const shown = b.cmds.slice(hidden);
  return (
    <div className="tx-cmds">
      <div className="tx-cmds-head">
        <Step step={showStep ? b.step : undefined} />
        <span>{b.cmds.length} {b.cmds.length === 1 ? "command" : "commands"}</span>
        {b.cmds.length > VISIBLE && (
          <button className="link" onClick={() => setAll(!all)}>{all ? "Show fewer" : `Show ${hidden} earlier`}</button>
        )}
      </div>
      <ul>
        {shown.map((c, i) => {
          const isLast = i === shown.length - 1;
          const running = live && !c.result && (last ? isLast : false);
          return <CmdRow key={hidden + i} c={c} current={isLast || running} running={running} />;
        })}
      </ul>
    </div>
  );
}

function Sent({ e, showStep }: { e: Entry; showStep: boolean }) {
  const text = e.text ?? "";
  const { head, more } = firstLines(text, 8);
  const [open, setOpen] = useState(false);
  return (
    <div className="tx-sent">
      <div className="tx-label"><Step step={showStep ? e.step : undefined} />Sent to {e.role || "agent"}</div>
      <pre>{open || !more ? text : head}</pre>
      {more && <button className="link" onClick={() => setOpen(!open)}>{open ? "Show less" : "Show all"}</button>}
    </div>
  );
}

type Filter = "cmds" | "agent" | "sent" | "bc";
const FILTERS: [Filter, string][] = [["agent", "Agent"], ["cmds", "Commands"], ["sent", "Sent"], ["bc", "bc"]];

// tagSteps marks, for each block, whether its step tag is drawn: the first
// visible block and every visible block whose step differs from the one before it.
function tagSteps(list: Block[], off: Set<Filter>): boolean[] {
  let last: string | undefined = undefined;
  let first = true;
  return list.map((b) => {
    if (off.has(kindOf(b))) return false;
    const step = blockStep(b);
    const show = !!step && (first || step !== last);
    first = false;
    last = step;
    return show;
  });
}

function blockStep(b: Block): string | undefined {
  if (b.t === "cmds" || b.t === "output") return b.step;
  return b.e.step;
}

function kindOf(b: Block): Filter {
  if (b.t === "cmds") return "cmds";
  if (b.t === "output") return "agent";
  if (b.e.kind === "sent") return "sent";
  if (b.e.kind === "agent") return "agent";
  return "bc";
}

export function Transcript({ id, running, endedLabel }: { id: string; running: boolean; endedLabel: string }) {
  const { entries, ended } = useEntries(id);
  const list = useMemo(() => blocks(entries), [entries]);
  const [off, setOff] = useState<Set<Filter>>(new Set());
  const box = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const [behind, setBehind] = useState(false);
  const live = running && !ended;

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    if (stick.current) el.scrollTop = el.scrollHeight;
    else setBehind(true);
  }, [list]);

  const onScroll = () => {
    const el = box.current!;
    stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
    if (stick.current) setBehind(false);
  };
  const toBottom = () => {
    const el = box.current!;
    el.scrollTop = el.scrollHeight;
    stick.current = true;
    setBehind(false);
  };
  const toggle = (f: Filter) => {
    const n = new Set(off);
    if (n.has(f)) n.delete(f);
    else n.add(f);
    setOff(n);
  };

  // The step tag is shown only where the step changes among the entries on screen,
  // so a filter that hides entries never leaves a visible entry without its step.
  const tags = tagSteps(list, off);
  const lastCmds = list.reduce((acc, b, i) => (b.t === "cmds" ? i : acc), -1);
  return (
    <div className={`tx-wrap ${live ? "" : "ended"}`}>
      <div className="tx-filters" role="group" aria-label="Show">
        {FILTERS.map(([f, label]) => (
          <button key={f} className={`tx-f tx-f-${f} ${off.has(f) ? "" : "on"}`} aria-pressed={!off.has(f)} onClick={() => toggle(f)}>{label}</button>
        ))}
        {!live && <span className="tx-ended">{endedLabel}</span>}
      </div>
      <div className="tx" ref={box} onScroll={onScroll}>
        {list.length === 0 && <p className="muted tx-empty">{live ? "Waiting for output…" : "No output."}</p>}
        {list.map((b, i) => {
          if (off.has(kindOf(b))) return null;
          if (b.t === "cmds") return <CmdGroup key={i} b={b} live={live} last={i === lastCmds && i === list.length - 1} showStep={tags[i]} />;
          if (b.t === "output") return <pre key={i} className="tx-output"><Step step={tags[i] ? b.step : undefined} />{b.text.replace(/\s+$/, "")}</pre>;
          const e = b.e;
          switch (e.kind) {
            case "phase":
              return <div key={i} className="tx-phase"><span><Step step={tags[i] ? e.step : undefined} />{e.text}</span></div>;
            case "sent":
              return <Sent key={i} e={e} showStep={tags[i]} />;
            case "agent":
              return <div key={i} className="tx-agent"><Step step={tags[i] ? e.step : undefined} />{e.text}</div>;
            default:
              return (
                <div key={i} className={`tx-bc ${e.error ? "failed" : ""}`}>
                  <span className="tx-bc-tag">bc</span><Step step={tags[i] ? e.step : undefined} />{e.text}
                </div>
              );
          }
        })}
      </div>
      {behind && <button className="tx-jump" onClick={toBottom}>↓ New output</button>}
    </div>
  );
}
