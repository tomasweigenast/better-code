import type { Agent } from "../types";
import type { Traces } from "../live";
import { agentName, agentRole, agentState, stateLabel } from "../format";
import { Trace } from "./Trace";
import { Canvas, bbox, useNodeDrag, type Pt } from "./Canvas";

const NODE_W = 248;
const NODE_H = 96;
const COL_GAP = 72;
const ROW_GAP = 16;

function elapsed(a: Agent, now: number): string {
  const end = a.ended ? Date.parse(a.ended) : now;
  const secs = Math.max(0, Math.round((end - Date.parse(a.started)) / 1000));
  return secs < 60 ? `${secs}s` : `${Math.floor(secs / 60)}m ${secs % 60}s`;
}

const tone = (st: string) => (st === "idle" ? "pending" : st === "exited" ? "stopped" : st);

// SubagentGraph shows a session and the subagents it launched (bc delegate,
// workflow steps): the session on the left, one card per subagent.
export function SubagentGraph({ root, kids, traces, now, selected, onSelect }: {
  root: Agent; kids: Agent[]; traces: Traces; now: number; selected: string | null; onSelect: (id: string) => void;
}) {
  const colH = kids.length * (NODE_H + ROW_GAP) - ROW_GAP;
  const base: Record<string, Pt> = { [root.id]: { x: 0, y: Math.max(0, (colH - NODE_H) / 2) } };
  kids.forEach((k, i) => (base[k.id] = { x: NODE_W + COL_GAP, y: i * (NODE_H + ROW_GAP) }));
  const drag = useNodeDrag(`bc.sess.${root.id}.pos`, base);
  const pos = drag.pos;
  const { width, height } = bbox(pos, NODE_W, NODE_H);
  const rootSt = agentState(root);

  const card = (a: Agent, sub: string) => {
    const st = agentState(a);
    const p = pos[a.id];
    return (
      <div key={a.id} className={`node n-${tone(st)} ${a.id === selected ? "selected" : ""} ${drag.dragging.has(a.id) ? "dragging" : ""} ${drag.picked.has(a.id) ? "picked" : ""}`}
        style={{ left: p.x, top: p.y, width: NODE_W, height: NODE_H }}
        onPointerDown={(e) => drag.start(e, a.id)} onClickCapture={drag.clickGuard}>
        <button className="node-main" onClick={() => onSelect(a.id)} title="Show its output">
          <span className="node-name">{a === root ? agentName(a) : a.role || agentName(a)}</span>
          <span className="node-sub">{sub}</span>
          <span className="node-status">
            {a.ask ? "Needs your answer" : stateLabel[st]}
            <span className="node-time"> · {elapsed(a, now)}</span>
          </span>
          {a.running && <Trace data={traces[a.id]} state={st} />}
        </button>
      </div>
    );
  };

  return (
    <div className="plan">
      <div className="plan-head">
        <div>
          <h3>Subagents of {agentName(root)}</h3>
          <p className="muted">
            {kids.filter((k) => k.running).length} running, {kids.length} total
          </p>
        </div>
      </div>
      <Canvas width={width} height={height} storageKey={`bc.sess.${root.id}.view`} zoom={drag.zoom}
        onResetLayout={drag.reset} customized={drag.customized} onBackgroundClick={drag.clearPicked}
        onMarquee={(r, additive) => drag.pick(Object.keys(pos).filter((id) => {
          const p = pos[id];
          return p.x < r.x + r.w && p.x + NODE_W > r.x && p.y < r.y + r.h && p.y + NODE_H > r.y;
        }), additive)}
        reveal={selected && pos[selected] ? { ...pos[selected], w: NODE_W, h: NODE_H } : null}>
        <svg className="edges" width={width} height={height} aria-hidden>
          {kids.map((k) => {
            const a = pos[root.id], b = pos[k.id];
            const x1 = a.x + NODE_W, y1 = a.y + NODE_H / 2, x2 = b.x, y2 = b.y + NODE_H / 2;
            const mx = (x1 + x2) / 2;
            return <path key={k.id} d={`M${x1},${y1} C${mx},${y1} ${mx},${y2} ${x2},${y2}`}
              className={`edge e-${tone(agentState(k))}`} />;
          })}
        </svg>
        {card(root, `${agentRole(root)}${rootSt === "working" ? ", working" : ""}`)}
        {kids.map((k) => card(k, k.backend ? `${k.backend}${k.model ? `/${k.model}` : ""}` : agentRole(k)))}
      </Canvas>
    </div>
  );
}
