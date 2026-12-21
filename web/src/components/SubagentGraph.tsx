import type { Agent } from "../types";
import type { Traces } from "../live";
import { agentName, agentRole, agentState, stateLabel, type State } from "../format";
import { Trace } from "./Trace";
import { Canvas } from "./Canvas";
import { StatusIcon, TONE_WORD, type Tone } from "./GraphCards";

const NODE_W = 272;
const ROW = 64; // a card without a trace
const ROW_TRACE = 92; // a running card: the trace under it
const COL_GAP = 96;
const GAP = 12;

function elapsed(a: Agent, now: number): string {
  const end = a.ended ? Date.parse(a.ended) : now;
  const secs = Math.max(0, Math.round((end - Date.parse(a.started)) / 1000));
  return secs < 60 ? `${secs}s` : `${Math.floor(secs / 60)}m ${secs % 60}s`;
}

const TONE: Record<State, Tone> = { waiting: "waiting", working: "working", idle: "pending", failed: "failed", done: "done", exited: "stopped" };

// SubagentGraph shows a session and the subagents it launched (bc delegate,
// workflow steps): the session on the left, one card per subagent, on the
// same canvas as the plan graph.
export function SubagentGraph({ root, kids, traces, now, selected, onSelect }: {
  root: Agent; kids: Agent[]; traces: Traces; now: number; selected: string | null; onSelect: (id: string) => void;
}) {
  const hOf = (a: Agent) => (a.running ? ROW_TRACE : ROW);
  const kidsH = kids.reduce((s, k) => s + hOf(k), 0) + Math.max(0, kids.length - 1) * GAP;
  const height = Math.max(hOf(root), kidsH);
  const rootY = (height - hOf(root)) / 2;
  const pos = new Map<string, { x: number; y: number; h: number }>();
  pos.set(root.id, { x: 0, y: rootY, h: hOf(root) });
  let y = 0;
  for (const k of kids) {
    pos.set(k.id, { x: NODE_W + COL_GAP, y, h: hOf(k) });
    y += hOf(k) + GAP;
  }
  const width = kids.length ? NODE_W * 2 + COL_GAP : NODE_W;
  const rootSt = agentState(root);

  const card = (a: Agent, sub: string) => {
    const st = agentState(a);
    const p = pos.get(a.id)!;
    const t = TONE[st];
    return (
      <div key={a.id} className={`gh-card ${a.id === selected ? "selected" : ""}`} style={{ left: p.x, top: p.y, width: NODE_W, height: p.h }}>
        <div className={`gh-row t-${t}`}>
          <button type="button" className="gh-main" onClick={() => onSelect(a.id)} title="Show its output"
            aria-pressed={a.id === selected}>
            <span className="gh-line">
              <StatusIcon tone={t} word={a.ask ? "Needs your answer" : stateLabel[st]} />
              <span className="gh-name">{a === root ? agentName(a) : a.role || agentName(a)}</span>
              <span className="gh-time">{elapsed(a, now)}</span>
            </span>
            <span className="gh-sub">
              <span className={`gh-status t-${t}`}>{a.ask ? "Needs your answer" : TONE_WORD[t]}</span>
              <span> · {sub}</span>
            </span>
          </button>
          {a.running && <div className="gh-l4"><Trace data={traces[a.id]} state={st} /></div>}
        </div>
      </div>
    );
  };

  const edges = kids.map((k) => {
    const a = pos.get(root.id)!, b = pos.get(k.id)!;
    const x1 = a.x + NODE_W, y1 = a.y + a.h / 2, x2 = b.x, y2 = b.y + b.h / 2;
    const mx = (x1 + x2) / 2;
    return <path key={k.id} d={`M${x1},${y1} C${mx},${y1} ${mx},${y2} ${x2},${y2}`} className={`edge e-${TONE[agentState(k)]}`} />;
  });

  return (
    <div className="plan plan-subagents">
      <div className="plan-head">
        <div className="plan-title">
          <h3>Subagents of {agentName(root)}</h3>
          <p className="muted plan-summary">
            {kids.filter((k) => k.running).length} running, {kids.length} total
            {rootSt === "working" ? `, ${agentRole(root)} working` : ""}
          </p>
        </div>
      </div>
      <Canvas width={width} height={height} label={`Subagents of ${agentName(root)}`}
        reveal={selected && pos.has(selected) ? { ...pos.get(selected)!, w: NODE_W } : null}>
        <svg className="edges" width={width} height={height} aria-hidden>{edges}</svg>
        {card(root, `${agentRole(root)}${rootSt === "working" ? ", working" : ""}`)}
        {kids.map((k) => card(k, k.backend ? `${k.backend}${k.model ? `/${k.model}` : ""}` : agentRole(k)))}
      </Canvas>
    </div>
  );
}
