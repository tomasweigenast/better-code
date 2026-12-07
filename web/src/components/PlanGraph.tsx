import { useState } from "react";
import { api } from "../api";
import type { Agent, PlanView, StageView } from "../types";
import { humanize } from "../format";

const NODE_W = 216;
const NODE_H = 78;
const COL_GAP = 52;
const ROW_GAP = 14;

// waves assigns each stage a column: one more than its deepest dependency.
function layout(stages: StageView[]) {
  const depth: Record<string, number> = {};
  const byId = Object.fromEntries(stages.map((s) => [s.id, s]));
  const visit = (id: string, seen: Set<string>): number => {
    if (depth[id] !== undefined) return depth[id];
    if (seen.has(id)) return 0;
    seen.add(id);
    const deps = byId[id]?.depends_on ?? [];
    depth[id] = deps.length ? Math.max(...deps.map((d) => visit(d, seen) + 1)) : 0;
    return depth[id];
  };
  stages.forEach((s) => visit(s.id, new Set()));
  const cols: string[][] = [];
  stages.forEach((s) => (cols[depth[s.id]] ??= []).push(s.id));
  const pos: Record<string, { x: number; y: number }> = {};
  cols.forEach((col, c) => col.forEach((id, r) => (pos[id] = { x: c * (NODE_W + COL_GAP), y: r * (NODE_H + ROW_GAP) })));
  const rows = Math.max(1, ...cols.map((c) => c.length));
  return { pos, width: cols.length * (NODE_W + COL_GAP) - COL_GAP, height: rows * (NODE_H + ROW_GAP) - ROW_GAP };
}

function tone(s: StageView): string {
  if (s.phase === "awaiting_approval" || s.question) return "waiting";
  switch (s.status) {
    case "running": return "working";
    case "done": return "done";
    case "failed": case "blocked": return "failed";
    case "interrupted": case "cancelled": return "stopped";
    default: return "pending";
  }
}

export function PlanGraph({ plan, agents, selected, onSelect, onChanged }: {
  plan: PlanView; agents: Agent[]; selected: string | null; onSelect: (id: string) => void; onChanged: () => void;
}) {
  const [err, setErr] = useState<string | null>(null);
  const { pos, width, height } = layout(plan.stages);
  const live = new Set(agents.map((a) => a.id));
  const act = async (action: string, stage = "", text = "") => {
    setErr(null);
    try {
      await api.plan(plan.id, action, stage, text);
      onChanged();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <div className="plan">
      <div className="plan-head">
        <div>
          <h3>{plan.title || plan.id}{plan.title && <span className="plan-id mono">{plan.id}</span>}</h3>
          {plan.description && <p className="plan-desc">{plan.description}</p>}
          <p className="muted">
            {plan.complete ? "Finished" : plan.started ? "Running" : "Not started"}, {plan.summary}
          </p>
        </div>
        <div className="plan-actions">
          {!plan.started && !plan.complete && <button className="btn" onClick={() => act("start")}>Start plan</button>}
          {plan.active && <button className="btn danger-ghost" onClick={() => act("cancel")}>Cancel plan</button>}
        </div>
      </div>
      {err && <p className="error">{err}</p>}
      {plan.stages.filter((s) => s.question).map((s) => (
        <Question key={s.id} stage={s} onAnswer={(text) => act("answer", s.id, text)} />
      ))}
      <div className="graph-scroll">
        <div className="graph" style={{ width, height }}>
          <svg className="edges" width={width} height={height} aria-hidden>
            {plan.stages.flatMap((s) =>
              (s.depends_on ?? []).filter((d) => pos[d]).map((d) => {
                const a = pos[d], b = pos[s.id];
                const x1 = a.x + NODE_W, y1 = a.y + NODE_H / 2, x2 = b.x, y2 = b.y + NODE_H / 2;
                const mx = (x1 + x2) / 2;
                return <path key={`${d}-${s.id}`} d={`M${x1},${y1} C${mx},${y1} ${mx},${y2} ${x2},${y2}`} className={`edge e-${tone(s)}`} />;
              }),
            )}
          </svg>
          {plan.stages.map((s) => {
            const t = tone(s);
            const p = pos[s.id];
            const canOpen = !!s.session && live.has(s.session);
            return (
              <div key={s.id} className={`node n-${t} ${s.session && s.session === selected ? "selected" : ""}`}
                style={{ left: p.x, top: p.y, width: NODE_W, height: NODE_H }}>
                <button className="node-main" disabled={!canOpen} onClick={() => canOpen && onSelect(s.session!)}
                  title={s.error || s.title || s.id}>
                  <span className="node-name">{s.title || s.id}</span>
                  <span className="node-sub">
                    {s.kind === "checkpoint" ? "checkpoint" : s.executor}
                    {s.backend ? `, ${s.backend}` : ""}
                  </span>
                  <span className="node-status">{s.question ? "Needs your answer" : humanize(s.phase && s.status === "running" ? s.phase : s.status)}</span>
                </button>
                {s.phase === "awaiting_approval" && (
                  <span className="node-acts">
                    <button className="mini ok icon" onClick={() => act("approve", s.id)} title="Approve this stage" aria-label={`Approve ${s.id}`}>✓</button>
                    <button className="mini icon" onClick={() => act("reject", s.id)} title="Reject this stage" aria-label={`Reject ${s.id}`}>✕</button>
                  </span>
                )}
                {(t === "failed" || t === "stopped") && (
                  <span className="node-acts">
                    <button className="mini" onClick={() => act("retry", s.id)}>Retry</button>
                  </span>
                )}
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}

// Question is a stage waiting for the user's answer (merge conflict resolver).
function Question({ stage, onAnswer }: { stage: StageView; onAnswer: (text: string) => Promise<void> }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const send = async () => {
    if (!text.trim()) return;
    setBusy(true);
    await onAnswer(text.trim());
    setBusy(false);
    setText("");
  };
  return (
    <div className="decide question">
      <p><strong>{stage.title || stage.id}</strong> needs your answer to merge its dependencies:</p>
      <p className="question-text">{stage.question}</p>
      <div className="composer">
        <textarea value={text} placeholder="Your answer" onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) send(); }} aria-label={`Answer for ${stage.id}`} />
      </div>
      <div className="set-actions">
        <button className="btn primary" disabled={!text.trim() || busy} onClick={send}>Send answer</button>
      </div>
    </div>
  );
}
