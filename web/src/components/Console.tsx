import { QuestionBox } from "./QuestionBox";
import { PromptDialog } from "./PromptDialog";
import { SwitchAgent } from "./SwitchAgent";
import { useBackends } from "./AgentPicker";
import { Transcript } from "./Transcript";
import { LiveInfo, PermissionBanner } from "./LivePanel";
import { useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { api } from "../api";
import type { Agent } from "../types";
import type { Theme } from "../theme";
import { agentName, agentRole, agentState, badgeLabel, humanize } from "../format";

const darkTheme = {
  background: "#0f1424",
  foreground: "#dfe3f0",
  cursor: "#ffb547",
  selectionBackground: "#34406a",
  black: "#1b2236", red: "#ff6b81", green: "#4fd1c5", yellow: "#ffb547",
  blue: "#7d9bff", magenta: "#c79bff", cyan: "#62d6e8", white: "#dfe3f0",
  brightBlack: "#5d6788", brightRed: "#ff8fa0", brightGreen: "#7fe3d8", brightYellow: "#ffc978",
  brightBlue: "#a3b8ff", brightMagenta: "#dcbcff", brightCyan: "#91e6f2", brightWhite: "#ffffff",
};

const lightTheme = {
  background: "#fbfcfe",
  foreground: "#1f2745",
  cursor: "#b86e00",
  selectionBackground: "#cdd6f2",
  black: "#1f2745", red: "#c8233f", green: "#0b7f75", yellow: "#9a5d00",
  blue: "#2f55d4", magenta: "#8a3fc7", cyan: "#0a7d94", white: "#c9cfdf",
  brightBlack: "#6b7493", brightRed: "#e0445f", brightGreen: "#109c90", brightYellow: "#b86e00",
  brightBlue: "#4a6ef0", brightMagenta: "#a35ce0", brightCyan: "#1597b0", brightWhite: "#8d95b0",
};

const termTheme = (t: Theme) => (t === "light" ? lightTheme : darkTheme);

function decode(b64: string): Uint8Array {
  const s = atob(b64);
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

export function Console({ agent, theme, onClose, onChanged }: { agent: Agent; theme: Theme; onClose: () => void; onChanged: () => void }) {
  const box = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const [ended, setEnded] = useState(!agent.running);
  const [feedback, setFeedback] = useState("");
  const [submittedCheckDecision, setSubmittedCheckDecision] = useState("");
  const [queuedPrompt, setQueuedPrompt] = useState("");
  const [isQueueOpen, setQueueOpen] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [armKill, setArmKill] = useState(false);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [switching, setSwitching] = useState(false);
  const delegate = agent.kind === "delegate";
  const backends = useBackends({ project: delegate ? agent.dir : undefined });
  const headless = agent.kind === "headless" || delegate; // no PTY: read-only output
  const interactive = !headless && agent.running;
  const st = agentState(agent);

  // Terminal + output stream for PTY sessions (headless agents use
  // Transcript). Keyed by agent id in the parent, so this runs once per agent.
  useEffect(() => {
    if (headless) return;
    const term = new Terminal({
      fontFamily: '"JetBrains Mono", ui-monospace, Menlo, monospace',
      fontSize: 12.5,
      lineHeight: 1.15,
      theme: termTheme(theme),
      scrollback: 5000,
      cursorBlink: interactive,
      disableStdin: !interactive,
      cols: agent.cols || 120,
      rows: agent.rows || 40,
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(box.current!);
    termRef.current = term;
    fitRef.current = fit;

    // Keystrokes go straight to the PTY, batched per frame.
    let pending = "";
    let flush: number | undefined;
    const sub = term.onData((d) => {
      if (!interactive) return;
      pending += d;
      if (flush === undefined) {
        flush = window.setTimeout(() => {
          const data = pending;
          pending = "";
          flush = undefined;
          api.input(agent.id, data).catch(() => {});
        }, 8);
      }
    });

    let es: EventSource | null = null;
    let retry: number | undefined;
    let done = false;
    const open = () => {
      term.reset();
      es = new EventSource(`/api/sessions/${agent.id}/stream`);
      es.addEventListener("data", (m) => term.write(decode((m as MessageEvent).data)));
      es.addEventListener("exit", () => {
        done = true;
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
      window.clearTimeout(flush);
      sub.dispose();
      term.dispose();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (termRef.current) termRef.current.options.theme = termTheme(theme);
  }, [theme]);

  // With no bc attach terminal connected, the PTY follows this panel's size,
  // so the TUI fits without scrollbars. With one, the terminal wins and
  // "Fit to panel" stays manual.
  const autoFit = useRef(false);
  autoFit.current = interactive && !agent.attached;
  useEffect(() => {
    if (headless || !box.current) return;
    let t: number | undefined;
    const fitNow = () => {
      if (!autoFit.current) return;
      const dims = fitRef.current?.proposeDimensions();
      const term = termRef.current;
      if (!dims || !term || !dims.cols || !dims.rows) return;
      if (dims.cols === term.cols && dims.rows === term.rows) return;
      term.resize(dims.cols, dims.rows);
      api.resize(agent.id, dims.rows, dims.cols).catch(() => {});
    };
    const ro = new ResizeObserver(() => {
      window.clearTimeout(t);
      t = window.setTimeout(fitNow, 200);
    });
    ro.observe(box.current);
    return () => {
      ro.disconnect();
      window.clearTimeout(t);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [headless, agent.id]);

  // Follow size changes made elsewhere (bc attach resizes the PTY).
  useEffect(() => {
    const t = termRef.current;
    if (!t || headless || !agent.cols || !agent.rows) return;
    if (t.cols !== agent.cols || t.rows !== agent.rows) t.resize(agent.cols, agent.rows);
  }, [agent.cols, agent.rows, headless]);

  const run = async (f: () => Promise<{ message?: string }>, okText?: string) => {
    setMsg(null);
    try {
      const r = await f();
      if (okText || r.message) setMsg({ ok: true, text: okText ?? r.message! });
      onChanged();
      return true;
    } catch (e) {
      setMsg({ ok: false, text: e instanceof Error ? e.message : String(e) });
      return false;
    }
  };

  const fitPty = () => {
    const dims = fitRef.current?.proposeDimensions();
    if (!dims || !dims.cols || !dims.rows) return;
    termRef.current?.resize(dims.cols, dims.rows);
    run(() => api.resize(agent.id, dims.rows, dims.cols), `Resized to ${dims.cols}×${dims.rows}`);
  };

  const phase = agent.workflow || agent.phase;
  const waiting = agent.running && phase === "awaiting_approval";
  const checkDecision = agent.running && phase === "awaiting_checks" ? agent.check_decision : undefined;
  const actions = (agent.approval?.after ?? []).map((action) =>
    ({ commit: "commit the changes", clear: "clear the session context", next: "run the next queued prompt" })[action] ?? action
  );
  const approvalAction = actions.length
    ? `Approve to ${actions.join(", ")}.`
    : agent.stage ? "Approve to complete this stage." : "Approve to accept this result.";
  useEffect(() => {
    if (!waiting) setFeedback("");
  }, [waiting]);
  return (
    <section className="console" aria-label={`Agent ${agent.id}`}>
      <header className="console-head">
        <div className="console-title">
          <span className={`badge s-${st}`}>{badgeLabel(agent)}</span>
          <h2 title={(agent.command ?? []).join(" ")}>{agentName(agent)}</h2>
          <p className="muted">
            {agentRole(agent)}{agent.workflow || agent.phase ? `, ${humanize(agent.workflow || agent.phase)}` : ""}
          </p>
          <p className="console-dir mono" title={agent.dir}>{agent.id} in {agent.dir}{agent.resumed ? " (resumed)" : ""}</p>
        </div>
        <div className="row">
          {agent.plan && agent.dir && (
            <button className="btn" onClick={() => run(() => api.open(agent.dir), "Opened in editor")} title={`Open ${agent.dir} in your editor`}>Open in editor</button>
          )}
          <button className="icon-btn" onClick={onClose} aria-label="Close console">×</button>
        </div>
      </header>

      {delegate && (agent.brief || agent.answer || agent.error) && (
        <div className="delegate-info">
          {agent.brief && <p><span className="muted">Brief</span> {agent.brief}</p>}
          {agent.error && <p className="error">{agent.error}</p>}
          {agent.answer && <p><span className="muted">Answer</span> {agent.answer}</p>}
        </div>
      )}

      {agent.running && <PermissionBanner id={agent.id} live={agent.live} onChanged={onChanged} />}
      {agent.running && <LiveInfo live={agent.live} />}

      {agent.ask && (
        <QuestionBox key={agent.ask.id} who={agentName(agent)} q={agent.ask} onReply={(r) => api.answer(agent.ask!.id, r).then(onChanged)} />
      )}

      {agent.prompt && <PromptDialog prompt={agent.prompt} />}

      {checkDecision && !agent.ask && !agent.live?.permission && (
        <div className="decide">
          <p>Run checks for this turn?</p>
          <div className="row">
            {(["skip-checks", "run-checks"] as const).map((action) => (
              <button key={action} className={action === "skip-checks" ? "btn primary" : "btn"}
                disabled={submittedCheckDecision === checkDecision} onClick={async () => {
                  setSubmittedCheckDecision(checkDecision);
                  if (!await run(() => api.workflow(agent.id, action, checkDecision))) {
                    setSubmittedCheckDecision((prev) => prev === checkDecision ? "" : prev);
                  }
                }}>{action === "skip-checks" ? "Skip checks" : "Run checks"}</button>
            ))}
          </div>
        </div>
      )}

      {waiting && !agent.ask && !agent.live?.permission && (
        <div className="decide">
          <p>{approvalAction}</p>
          {agent.approval?.reason && <p className="error">{agent.approval.reason}</p>}
          <label className="field">
            <span>Rejection feedback (optional)</span>
            <textarea value={feedback} rows={3} onChange={(e) => setFeedback(e.target.value)} />
          </label>
          <div className="row">
            <button className="btn ok" onClick={() => run(() => api.workflow(agent.id, "approve"), "Approved")}>Approve</button>
            <button className="btn" onClick={() => run(() => api.workflow(agent.id, "reject", feedback), "Rejected").then((ok) => ok && setFeedback(""))}>
              Reject
            </button>
          </div>
        </div>
      )}

      {headless ? (
        <Transcript id={agent.id} running={agent.running} endedLabel={delegate ? "Delegation finished" : "Stage finished"} />
      ) : (
        <div className={`term-wrap ${ended ? "ended" : ""}`} onClick={() => termRef.current?.focus()}>
          <div ref={box} className="term" />
          {ended && <div className="term-ended">{`Process exited (${agent.exit})`}</div>}
        </div>
      )}

      {interactive ? (
        <div className="composer">
          {isQueueOpen && (
            <form className="queue-form" onSubmit={(e) => {
              e.preventDefault();
              if (!queuedPrompt.trim()) return;
              run(() => api.workflow(agent.id, "queue-add", queuedPrompt), "Added to the queue").then((ok) => {
                if (ok) {
                  setQueuedPrompt("");
                  setQueueOpen(false);
                }
              });
            }}>
              <label className="field">
                <span>Prompt to queue</span>
                <textarea rows={3} autoFocus value={queuedPrompt} onChange={(e) => setQueuedPrompt(e.target.value)} />
              </label>
              <button className="btn primary" disabled={!queuedPrompt.trim()}>Add to queue</button>
            </form>
          )}
          <div className="tools">
            <button className="mini" onClick={() => api.input(agent.id, "\x1b")} title="Send Escape (interrupts Claude)">Esc</button>
            <button className="mini" onClick={() => api.input(agent.id, "\x03")} title="Send Ctrl-C">Ctrl-C</button>
            <button className="mini" onClick={() => setQueueOpen(!isQueueOpen)} aria-expanded={isQueueOpen}>Queue prompt</button>
            {!agent.workflow && agent.kind === "session" && (
              <button className="mini" onClick={() => run(() => api.workflow(agent.id, "start"))} title="Arm the workflow and run the next queued prompt">
                Start workflow
              </button>
            )}
            <button className="mini" onClick={fitPty} title="Resize the terminal to this panel (affects attached terminals too)">Fit to panel</button>
            {agent.kind === "session" && (renaming === null ? (
              <button className="mini" onClick={() => setRenaming(agent.name ?? "")} title="Name this session (usable instead of its id)">Rename</button>
            ) : (
              <form className="row" onSubmit={(e) => {
                e.preventDefault();
                run(() => api.rename(agent.id, renaming.trim()), renaming.trim() ? "Renamed" : "Name cleared").then((ok) => ok && setRenaming(null));
              }}>
                <input className="mini-input" autoFocus value={renaming} onChange={(e) => setRenaming(e.target.value)}
                  onKeyDown={(e) => e.key === "Escape" && setRenaming(null)} placeholder="name" aria-label="Session name" />
                <button className="mini">Save</button>
              </form>
            ))}
            <span className="spacer" />
            <button className={`mini danger ${armKill ? "armed" : ""}`}
              onClick={() => (armKill ? run(() => api.kill(agent.id), "Killed") : setArmKill(true))}
              onBlur={() => setArmKill(false)}>
              {armKill ? "Click again to kill" : "Kill"}
            </button>
          </div>
        </div>
      ) : delegate && agent.stoppable && agent.running ? (
        <div className="composer">
          {agent.waiting && (
            <p className="banner warn" role="alert">
              Waiting for another agent: {agent.waiting}. Pick the agent that takes over its work, or stop it.
            </p>
          )}
          {switching ? (
            <SwitchAgent backends={backends} initial={{ backend: agent.backend === "claude" ? "" : agent.backend }}
              label={agent.waiting ? "Continue with this agent" : "Switch agent"}
              onCancel={() => setSwitching(false)}
              onSubmit={(v) => run(() => api.switchDelegation(agent.id, v), "Agent switch requested").then((ok) => ok && setSwitching(false))} />
          ) : (
            <div className="tools">
              {agent.switches?.length ? <span className="muted" title={agent.switches.join("\n")}>{agent.switches.length} agent switch(es)</span> : null}
              <span className="spacer" />
              <button className={`mini ${agent.waiting ? "primary" : ""}`} onClick={() => setSwitching(true)}>Switch agent</button>
              <button className="mini danger" onClick={() => run(() => api.stopDelegation(agent.id), "Stop requested")}>
                Stop
              </button>
            </div>
          )}
        </div>
      ) : (
        <p className="console-note muted">
          {delegate
            ? "Delegation output is read-only."
            : headless ? "Headless stages run without a terminal; their output is shown read-only." : "This session has ended."}
        </p>
      )}
      {msg && <p className={msg.ok ? "flash" : "error"} role="status">{msg.text}</p>}
    </section>
  );
}
