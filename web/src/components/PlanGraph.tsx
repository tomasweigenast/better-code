import { useEffect, useMemo, useState } from "react";
import { QuestionBox } from "./QuestionBox";
import { PromptDialog } from "./PromptDialog";
import { Trace } from "./Trace";
import { StepsEditor } from "./StepsEditor";
import { PlanSettings } from "./PlanSettings";
import { AgentPicker, useBackends } from "./AgentPicker";
import { SwitchAgent } from "./SwitchAgent";
import { api } from "../api";
import { Canvas, bbox, useNodeDrag, type Pt, type Rect } from "./Canvas";
import { layoutGraph, routeKey, type LNode } from "./planLayout";
import type { Agent, FinishStep, PlanView, StageEdit, StageView } from "../types";
import type { Traces } from "../live";
import { ago, humanize, liveLine, money } from "../format";
import { allow, deny } from "./LivePanel";

const NODE_W = 248;
const NODE_H = 104;
const ROW_GAP = 28;
const STEPS_H = 72; // lane of workflow-step cards under each node
const STEP_TOP = 40; // card top, below the node
const STEP_CARD_H = 24;
const STEPS_SHOWN = 3;

const FIN_H = 72; // finish step nodes, stacked in a column after the stages
const FIN_GAP = 28;

type StepSlot = { key: string; name: string; runs: Agent[]; ghost: boolean; commit?: boolean };

// finishRows are the steps after every stage: their recorded progress once
// the stages are done, else the configured ones (pending). commit runs
// inside each stage, so it is not a row.
function finishRows(plan: PlanView): FinishStep[] {
  if (plan.finish.length) return plan.finish;
  const rest = plan.finish_cfg.filter((x) => x !== "commit");
  if (!rest.length) return [];
  return ["handoff", ...rest].map((name) => ({ name, status: "pending" }));
}

const finId = (name: string) => `__fin_${name}`;
const FIN = "__fin"; // the finish column as one layout node, fed by the sinks

const FIN_LABEL: Record<string, string> = {
  handoff: "Hand off", merge: "Merge", tests: "Tests and build", push: "Push", pr: "Pull request", clean: "Clean up",
};

function finTone(f: FinishStep): string {
  switch (f.status) {
    case "sent": return "working";
    case "done": return "done";
    case "failed": return "failed";
    case "skipped": return "stopped";
    default: return "pending";
  }
}

// commitTone is the state of a stage's commit card.
function commitTone(s: StageView): string {
  if (s.phase === "committing") return "working";
  if (s.status === "done") return "done";
  if (s.status === "failed" || s.status === "blocked") return "failed";
  return "pending";
}

// stepSlots lists a stage's steps: the planned ones in order, then any other
// step that ran (a fix round, say). Each slot carries its runs (latest last);
// a slot without runs is a ghost. Keys stay stable as runs arrive.
function stepSlots(stage: string, runs: Agent[], planned: string[]): StepSlot[] {
  const by = new Map<string, Agent[]>();
  for (const n of planned) by.set(n, []);
  for (const a of runs) {
    const n = a.role ?? "step";
    by.set(n, [...(by.get(n) ?? []), a]);
  }
  return [...by.entries()].map(([n, rs]) => ({ key: `step-${stage}-${n}`, name: n, runs: rs, ghost: rs.length === 0 }));
}

function stepTone(a?: Agent): string {
  if (!a) return "pending";
  if (a.running) return "working";
  if (a.exit || a.verdict === "fail") return "failed";
  return a.verdict === "fix" ? "fix" : "done";
}

const STEP_W = 76;

// stepX is the left of the i-th of n step cards, centered under the node.
function stepX(nodeX: number, i: number, n: number) {
  const gap = 8;
  const total = n * STEP_W + (n - 1) * gap;
  return nodeX + (NODE_W - total) / 2 + i * (STEP_W + gap);
}

// edgePath curves from one card to the next, running straight through the
// lanes (via) the layout left free in the columns in between. Lanes a moved
// card has left behind are skipped.
function edgePath(x1: number, y1: number, x2: number, y2: number, via: Pt[] = []) {
  let d = `M${x1},${y1}`;
  let cx = x1, cy = y1;
  const curve = (x: number, y: number) => {
    const mx = (cx + x) / 2;
    d += ` C${mx},${cy} ${mx},${y} ${x},${y}`;
    cx = x;
    cy = y;
  };
  for (const p of via) {
    if (p.x < cx || p.x + NODE_W > x2) continue;
    curve(p.x, p.y);
    d += ` L${p.x + NODE_W},${p.y}`;
    cx = p.x + NODE_W;
  }
  curve(x2, y2);
  return d;
}

function tone(s: StageView): string {
  if (s.phase === "awaiting_approval" || s.phase === "awaiting_checks" || s.ask || s.question || s.live?.permission) return "waiting";
  switch (s.status) {
    case "running": return "working";
    case "done": return "done";
    case "failed": case "blocked": return "failed";
    case "interrupted": case "cancelled": return "stopped";
    default: return "pending";
  }
}

function elapsed(s: StageView, now: number): string {
  if (!s.started) return "";
  const end = s.ended ? Date.parse(s.ended) : now;
  const secs = Math.max(0, Math.round((end - Date.parse(s.started)) / 1000));
  return secs < 60 ? `${secs}s` : `${Math.floor(secs / 60)}m ${secs % 60}s`;
}

export function PlanGraph({ plan, agents, traces, now, selected, onSelect, onChanged, big = false }: {
  plan: PlanView; agents: Agent[]; traces: Traces; now: number; selected: string | null;
  onSelect: (id: string) => void; onChanged: () => void; big?: boolean;
}) {
  const [err, setErr] = useState<string | null>(null);
  const [focus, setFocus] = useState<string | null>(null);
  const [between, setBetween] = useState<string | null>(null); // stage whose outgoing steps are edited
  // Plan settings open by default until the plan starts: configure, then start.
  const [settings, setSettings] = useState(() => !plan.started && !plan.complete);
  const openBetween = (id: string) => { setFocus(null); setSettings(false); setBetween(between === id ? null : id); };
  const [armDelete, setArmDelete] = useState(false);
  const live = new Set(agents.map((a) => a.id));
  // Workflow steps (review, tests, fix...) run as child agents of the stage session.
  const stepsOf = (st: StageView) => st.session ? agents.filter((a) => a.kind === "delegate" && a.parent === st.session) : [];
  const planned = (st: StageView) => (st.steps ?? []).flat().map((x) => x.name);
  const commits = plan.finish_cfg.includes("commit");
  const hasCommit = (st: StageView) => commits && st.kind !== "checkpoint";
  // A stage's cards: its workflow steps, then its commit.
  const slotsOf = (st: StageView): StepSlot[] => {
    const all = stepSlots(st.id, stepsOf(st), planned(st));
    return hasCommit(st) ? [...all, { key: `step-${st.id}-__commit`, name: "commit", runs: [], ghost: false, commit: true }] : all;
  };
  const hasSteps = plan.stages.some((st) => stepsOf(st).length > 0 || planned(st).length > 0 || hasCommit(st));
  const slotH = NODE_H + (hasSteps ? STEPS_H : 0);
  const fin = finishRows(plan);
  // Stages nothing depends on lead to the hand-off.
  const sinks = plan.stages.filter((s) => !plan.stages.some((x) => (x.depends_on ?? []).includes(s.id)));
  // Each stage takes the room of its card plus its steps lane, if it has one.
  const nodes: LNode[] = plan.stages.map((st) => ({
    id: st.id, deps: st.depends_on ?? [],
    h: NODE_H + (stepsOf(st).length > 0 || planned(st).length > 0 || hasCommit(st) ? STEPS_H : 0),
  }));
  if (fin.length) nodes.push({ id: FIN, deps: sinks.map((s) => s.id), h: fin.length * (FIN_H + FIN_GAP) - FIN_GAP });
  const shape = JSON.stringify(nodes);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const auto = useMemo(() => {
    const l = layoutGraph(nodes, NODE_W, ROW_GAP);
    const at = l.pos[FIN];
    if (at) {
      delete l.pos[FIN];
      fin.forEach((f, i) => (l.pos[finId(f.name)] = { x: at.x, y: at.y + i * (FIN_H + FIN_GAP) }));
    }
    return l;
  }, [shape, fin.map((f) => f.name).join()]);
  // pos2: positions saved against the older, tighter layout don't carry over.
  const drag = useNodeDrag(`bc.plan.${plan.id}.pos2`, auto.pos);
  const pos = drag.pos;
  const sizeOf = (id: string) => (id.startsWith(FIN) ? FIN_H : NODE_H);
  const onMarquee = (r: Rect, additive: boolean) => drag.pick(Object.keys(pos).filter((id) => {
    const p = pos[id];
    return p.x < r.x + r.w && p.x + NODE_W > r.x && p.y < r.y + r.h && p.y + sizeOf(id) > r.y;
  }), additive);
  const { width, height } = bbox(pos, NODE_W, slotH);
  const act = async (fn: () => Promise<unknown>) => {
    setErr(null);
    try {
      await fn();
      onChanged();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  };
  const plain = (action: string, stage = "", text = "") => act(() => api.plan(plan.id, action, stage, text));
  const focused = plan.stages.find((s) => s.id === focus);
  const betweenStage = between ? plan.stages.find((x) => x.id === between) : undefined;
  const showSettings = settings && !plan.complete;
  const side = !!betweenStage || !!focused || showSettings;
  // Esc closes the open stage or steps panel.
  useEffect(() => {
    if (!side) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || drag.picked.size) return; // Esc drops a selection first
      setFocus(null);
      setBetween(null);
      setSettings(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [side, drag.picked.size]);
  const running = plan.stages.filter((s) => s.status === "running").length;
  const handoffLive = !!plan.handoff && live.has(plan.handoff);
  // Keep the card of the agent shown in the console in view.
  let reveal: Rect | null = null;
  for (const st of plan.stages) {
    const p = pos[st.id];
    if (!p || !selected) continue;
    if (st.session === selected) reveal = { x: p.x, y: p.y, w: NODE_W, h: NODE_H };
    else {
      const slots = slotsOf(st).slice(-STEPS_SHOWN);
      const i = slots.findIndex((sl) => sl.runs.some((a) => a.id === selected));
      if (i >= 0) reveal = { x: stepX(p.x, i, slots.length), y: p.y + NODE_H + STEP_TOP, w: STEP_W, h: STEP_CARD_H };
    }
  }
  const hp = pos[finId("handoff")];
  if (selected && hp && selected === plan.handoff) reveal = { x: hp.x, y: hp.y, w: NODE_W, h: FIN_H };

  return (
    <div className={`plan ${big ? "plan-big" : ""}`}>
      <div className="plan-head">
        <div>
          <h3>{plan.title || plan.id}{plan.title && <span className="plan-id mono">{plan.id}</span>}</h3>
          {plan.description && <p className="plan-desc">{plan.description}</p>}
          <p className="muted">
            {plan.finished || (plan.complete && !fin.length) ? "Finished" : plan.complete ? "Stages done, finishing" : plan.started ? `Running${running ? `, ${running} at once` : ""}` : "Not started"}, {plan.summary}
            {!plan.complete ? `, max ${plan.max_parallel} at once` : ""}{plan.on_done === "ask" && !plan.complete ? ", confirms each stage" : ""}
            {plan.cost ? `, ${money(plan.cost)}` : ""}
          </p>
        </div>
        <div className="plan-actions">
          {!plan.complete && (
            <button className={`btn ${showSettings ? "selected" : ""}`} aria-expanded={showSettings}
              onClick={() => { setFocus(null); setBetween(null); setSettings(!settings); }}
              title="Stages at once, stage defaults and steps">Settings</button>
          )}
          {!plan.started && !plan.complete && <button className="btn primary" onClick={() => plain("start")}>Start plan</button>}
          {plan.active && !plan.complete && <button className="btn danger-ghost" onClick={() => plain("cancel")}>Cancel plan</button>}
          {!(plan.started && !plan.complete) && (armDelete ? (
            <>
              <button className="btn danger" onClick={() => act(() => api.plan(plan.id, "delete"))}>Delete for good</button>
              <button className="btn" onClick={() => setArmDelete(false)}>Keep</button>
            </>
          ) : (
            <button className="btn danger-ghost" onClick={() => setArmDelete(true)}
              title="Removes the plan, its logs and worktrees. The bc/<plan>/* branches stay.">Delete</button>
          ))}
        </div>
      </div>
      {err && <p className="error">{err}</p>}
      {plan.stages.filter((s) => s.ask).map((s) => (
        <QuestionBox key={s.ask!.id} who={s.title || s.id} q={s.ask!} onReply={(r) => act(() => api.answer(s.ask!.id, r))} />
      ))}
      <div className={`plan-body ${side ? "has-side" : ""}`}>
      <Canvas width={width} height={height} storageKey={`bc.plan.${plan.id}.view`} zoom={drag.zoom}
        onResetLayout={drag.reset} customized={drag.customized} reveal={reveal}
        onMarquee={onMarquee} onBackgroundClick={drag.clearPicked}>
          <svg className="edges" width={width} height={height} aria-hidden>
            <defs>
              <marker id="arrow" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
                <path d="M0,0 L8,4 L0,8 z" className="arrow-head" />
              </marker>
            </defs>
            {hasSteps && plan.stages.flatMap((s) => {
              const p = pos[s.id];
              const slots = slotsOf(s).slice(-STEPS_SHOWN);
              return slots.map((sl, i) => {
                const cx = stepX(p.x, i, slots.length) + STEP_W / 2;
                const top = p.y + NODE_H, bottom = p.y + NODE_H + STEP_TOP;
                if (sl.commit) {
                  const t = commitTone(s);
                  return <path key={`loop-${sl.key}`} d={`M${cx},${top} L${cx},${bottom - 1}`}
                    className={`edge edge-out ${t === "pending" ? "ghost" : ""}`} markerEnd="url(#arrow)" />;
                }
                const last = sl.runs[sl.runs.length - 1];
                const t = stepTone(last);
                const back = !last || last.running ? "edge-back pending" : `edge-back b-${t}`;
                return (
                  <g key={`loop-${sl.key}`}>
                    <path d={`M${cx - 9},${top} L${cx - 9},${bottom - 1}`} className={`edge edge-out ${sl.ghost ? "ghost" : ""}`} markerEnd="url(#arrow)" />
                    <path d={`M${cx + 9},${bottom} L${cx + 9},${top + 1}`} className={`edge ${back}`} markerEnd="url(#arrow)" />
                  </g>
                );
              });
            })}
            {plan.stages.flatMap((s) =>
              (s.depends_on ?? []).filter((d) => pos[d]).map((d) => {
                const a = pos[d], b = pos[s.id];
                const x1 = a.x + NODE_W, y1 = a.y + NODE_H / 2, x2 = b.x, y2 = b.y + NODE_H / 2;
                const path = edgePath(x1, y1, x2, y2, auto.routes[routeKey(d, s.id)]);
                return (
                  <g key={`${d}-${s.id}`}>
                    <path d={path} className={`edge e-${tone(s)} ${between === d ? "edge-sel" : ""}`} />
                    <path d={path} className="edge-hit" onClick={() => openBetween(d)} />
                  </g>
                );
              }),
            )}
            {fin.length > 0 && pos[finId("handoff")] && sinks.filter((s) => pos[s.id]).map((s) => {
              const a = pos[s.id], b = pos[finId("handoff")];
              const x1 = a.x + NODE_W, y1 = a.y + NODE_H / 2, x2 = b.x, y2 = b.y + FIN_H / 2;
              return <path key={`fin-${s.id}`} d={edgePath(x1, y1, x2, y2, auto.routes[routeKey(s.id, FIN)])}
                className={`edge e-${finTone(fin[0])}`} markerEnd="url(#arrow)" />;
            })}
            {fin.slice(1).map((f, i) => {
              const a = pos[finId(fin[i].name)], b = pos[finId(f.name)];
              if (!a || !b) return null;
              const x1 = a.x + NODE_W / 2, y1 = a.y + FIN_H, x2 = b.x + NODE_W / 2, y2 = b.y;
              const my = (y1 + y2) / 2;
              return <path key={`fin-${f.name}`} d={`M${x1},${y1} C${x1},${my} ${x2},${my} ${x2},${y2 - 1}`}
                className={`edge e-${finTone(f)}`} markerEnd="url(#arrow)" />;
            })}
          </svg>
          {plan.stages.filter((src) => pos[src.id] && plan.stages.some((x) => (x.depends_on ?? []).includes(src.id))).map((src) => {
            // One gate per stage, where its edges leave the card.
            const a = pos[src.id];
            const n = (src.steps ?? []).flat().length;
            const gate = src.on_done === "ask";
            return (
              <button key={`gate-${src.id}`} className={`gate ${gate ? "gate-ask" : ""} ${between === src.id ? "selected" : ""}`}
                style={{ left: a.x + NODE_W + 10, top: a.y + NODE_H / 2 - 12 }}
                onClick={() => openBetween(src.id)} aria-expanded={between === src.id}
                title={`After ${src.id}: ${n} step${n === 1 ? "" : "s"}${gate ? ", waits for your OK" : ""}. Click to change`}>
                {gate ? "⏸" : n}
              </button>
            );
          })}
          {plan.stages.map((s) => {
            const t = tone(s);
            const p = pos[s.id];
            const hasLive = !!s.session && live.has(s.session);
            const isSel = focus === s.id || (!!s.session && s.session === selected);
            return (
              <div key={s.id} className={`node n-${t} ${isSel ? "selected" : ""} ${drag.dragging.has(s.id) ? "dragging" : ""} ${drag.picked.has(s.id) ? "picked" : ""}`}
                style={{ left: p.x, top: p.y, width: NODE_W, height: NODE_H }}
                onPointerDown={(e) => drag.start(e, s.id)} onClickCapture={drag.clickGuard}>
                <button className="node-main" onClick={() => {
                  // A live stage opens in the console (which shows its prompt
                  // and options); any other stage opens its detail here.
                  setBetween(null);
                  setSettings(false);
                  if (hasLive) {
                    setFocus(null);
                    onSelect(s.session!);
                  } else setFocus(focus === s.id ? null : s.id);
                }} title={s.error || s.title || s.id} aria-expanded={focus === s.id}>
                  <span className="node-name">{s.title || s.id}</span>
                  <span className="node-sub">
                    {s.kind === "checkpoint" ? "checkpoint" : s.executor}
                    {s.backend ? `, ${s.backend}` : ""}{s.model ? `/${s.model}` : ""}{s.effort ? ` ${s.effort}` : ""}
                  </span>
                  <span className="node-status">
                    {s.ask ? "Needs your answer" : s.live?.permission ? `Needs permission: ${s.live.permission.tool}` : humanize(s.phase && s.status === "running" ? s.phase : s.status)}
                    {s.started && <span className="node-time"> · {elapsed(s, now)}</span>}
                    {s.status === "running" && s.session && <span className="node-sess mono" title="Session id"> · {s.session}</span>}
                  </span>
                  {s.status === "running" && liveLine(s.live, now) && <span className="node-sub mono" title={s.live?.permission?.summary || s.live?.todos?.current}>{liveLine(s.live, now)}</span>}
                  {s.status === "running" && s.session && <Trace data={traces[s.session]} state={t === "waiting" ? "waiting" : "working"} />}
                </button>
                {s.status === "running" && s.session && s.live?.permission && (
                  <span className="node-acts">
                    <button className="mini ok" onClick={() => act(() => allow(s.session!))} title={s.live.permission.summary || "Allow"}>Allow</button>
                    <button className="mini" onClick={() => act(() => deny(s.session!))}>Deny</button>
                  </span>
                )}
                {s.status === "running" && s.phase === "awaiting_approval" && (
                  <span className="node-acts">
                    <button className="mini ok icon" onClick={() => plain("approve", s.id)} title="Approve this stage" aria-label={`Approve ${s.id}`}>✓</button>
                    <button className="mini icon" onClick={() => plain("reject", s.id)} title="Reject this stage" aria-label={`Reject ${s.id}`}>✕</button>
                  </span>
                )}
                {s.status === "running" && s.phase === "waiting_confirmation" && <span className="node-sub muted">Waiting for agent confirmation</span>}
                {(t === "failed" || t === "stopped") && (
                  <span className="node-acts">
                    <button className="mini" onClick={() => plain("retry", s.id)}>Retry</button>
                  </span>
                )}
              </div>
            );
          })}
          {hasSteps && plan.stages.flatMap((s) => {
            const p = pos[s.id];
            const all = slotsOf(s);
            const slots = all.slice(-STEPS_SHOWN);
            const hidden = all.length - slots.length;
            // Each step: an arrow from the stage to it and one back (its
            // findings feed the stage; dashed amber when they asked for a fix).
            return [
              hidden > 0 && <span key={`more-${s.id}`} className="step-more" style={{ left: p.x - 4, top: p.y + NODE_H + STEP_TOP + 4 }}
                title={`${hidden} more steps`}>+{hidden}</span>,
              ...slots.map((sl, i) => {
                const last = sl.runs[sl.runs.length - 1];
                const t = sl.ghost ? "pending" : stepTone(last);
                const style = { left: stepX(p.x, i, slots.length), top: p.y + NODE_H + STEP_TOP, width: STEP_W, height: STEP_CARD_H };
                if (sl.commit) {
                  const ct = commitTone(s);
                  const n = s.commits?.length ?? 0;
                  const what = ct === "working" ? "committing" : s.status === "done" ? (n ? s.commits!.join("\n") : "nothing to commit")
                    : "bc commits the stage once it is approved";
                  return (
                    <button key={sl.key} className={`step-card n-${ct} ${focus === s.id ? "selected" : ""}`} style={style}
                      onClick={() => { setBetween(null); setSettings(false); setFocus(focus === s.id ? null : s.id); }}
                      title={`commit: ${what}`}>
                      <span className="sdot" />commit{n > 1 && <span className="step-runs">×{n}</span>}
                    </button>
                  );
                }
                if (sl.ghost) {
                  return (
                    <button key={sl.key} className="step-card n-pending" style={style} onClick={() => openBetween(s.id)}
                      title={`${sl.name} runs after this stage's turn. Click to change the steps`}>{sl.name}</button>
                  );
                }
                const verdict = last.running ? "running" : last.exit ? "failed" : last.verdict === "fix" ? "sent fixes back" : "passed";
                return (
                  <button key={sl.key} className={`step-card n-${t} ${last.id === selected ? "selected" : ""}`} style={style}
                    onClick={() => onSelect(last.id)} aria-pressed={last.id === selected}
                    title={`${sl.name}: ${verdict}${sl.runs.length > 1 ? `, run ${sl.runs.length} times` : ""}. Show its output`}>
                    <span className="sdot" />{sl.name}{sl.runs.length > 1 && <span className="step-runs">×{sl.runs.length}</span>}
                  </button>
                );
              }),
            ];
          })}
          {fin.map((f) => {
            const p = pos[finId(f.name)];
            if (!p) return null;
            const t = finTone(f);
            const isHandoff = f.name === "handoff";
            const merged = Object.entries(f.merged ?? {});
            const url = f.name === "pr" && f.note?.startsWith("http") ? f.note : "";
            const sub = isHandoff
              ? (plan.handoff ? `to session ${plan.handoff}` : "to the session that started the plan")
              : f.name === "merge" && merged.length ? `${merged.filter(([, v]) => v).length} of ${merged.length} branches in`
                : url ? "" : f.note ?? "";
            const canAct = plan.complete && !isHandoff && (f.status === "sent" || f.status === "failed" || f.status === "pending");
            const canResend = plan.complete && isHandoff && f.status !== "skipped";
            return (
              <div key={finId(f.name)} className={`node fin-node n-${t} ${isHandoff && plan.handoff && plan.handoff === selected ? "selected" : ""} ${drag.dragging.has(finId(f.name)) ? "dragging" : ""} ${drag.picked.has(finId(f.name)) ? "picked" : ""}`}
                style={{ left: p.x, top: p.y, width: NODE_W, height: FIN_H }}
                onPointerDown={(e) => drag.start(e, finId(f.name))} onClickCapture={drag.clickGuard}>
                <button className="node-main" disabled={!(isHandoff && handoffLive)}
                  onClick={() => isHandoff && plan.handoff && onSelect(plan.handoff)}
                  title={[f.note, ...merged.map(([b, v]) => `${v ? "✓" : "·"} ${b}`)].filter(Boolean).join("\n") || FIN_LABEL[f.name] || f.name}>
                  <span className="node-name">{FIN_LABEL[f.name] ?? f.name}</span>
                  {sub && <span className="node-sub">{sub}</span>}
                  <span className="node-status">{f.status === "sent" ? (isHandoff ? "Sent" : "In the main session's hands") : humanize(f.status)}</span>
                </button>
                {f.name === "merge" && merged.length > 0 && (
                  <span className="fin-branches" aria-hidden>
                    {merged.map(([b, v]) => <span key={b} className={`bdot ${v ? "in" : ""}`} title={b} />)}
                  </span>
                )}
                <span className="node-acts">
                  {url && <a className="mini" href={url} target="_blank" rel="noreferrer">Open PR</a>}
                  {canResend && (f.status !== "done" || !handoffLive) && (
                    <button className="mini" onClick={() => plain("handoff")} title="Send the finish steps to the main session again">Resend</button>
                  )}
                  {canAct && <>
                    <button className="mini ok" onClick={() => plain("step", f.name, "done")} title={`Mark ${f.name} done${f.name === "merge" ? " (checked in git)" : ""}`}>Done</button>
                    <button className="mini" onClick={() => plain("step", f.name, "skipped")} title={`Skip ${f.name}`}>Skip</button>
                  </>}
                </span>
              </div>
            );
          })}
      </Canvas>
      {side && (
        <aside className="plan-side">
          {showSettings && (
            <PlanSettings plan={plan} onClose={() => setSettings(false)} act={act}
              onStart={!plan.started ? () => { setSettings(false); plain("start"); } : undefined} />
          )}
          {betweenStage && (
            <StepsEditor key={betweenStage.id} plan={plan} from={betweenStage}
              next={plan.stages.filter((x) => (x.depends_on ?? []).includes(betweenStage.id))}
              onClose={() => setBetween(null)} act={act} />
          )}
          {focused && (
            <StagePanel key={focused.id} plan={plan} stage={focused} now={now} live={!!focused.session && live.has(focused.session)}
              steps={focused.session ? agents.filter((a) => a.kind === "delegate" && a.parent === focused.session) : []}
              selected={selected} onSelect={onSelect} onSteps={() => openBetween(focused.id)}
              onOutput={() => focused.session && onSelect(focused.session)} onClose={() => setFocus(null)} act={act} />
          )}
        </aside>
      )}
      </div>
    </div>
  );
}


// StagePanel shows a stage's prompt and options; pending stages can be edited.
function StagePanel({ plan, stage: s, now, live, steps, selected, onSelect, onSteps, onOutput, onClose, act }: {
  plan: PlanView; stage: StageView; now: number; live: boolean;
  steps: Agent[]; selected: string | null; onSelect: (id: string) => void; onSteps: () => void;
  onOutput: () => void; onClose: () => void; act: (fn: () => Promise<unknown>) => Promise<void>;
}) {
  const backends = useBackends({ plan: plan.id });
  const stopped = ["failed", "cancelled", "interrupted", "blocked"].includes(s.status);
  const editable = (s.status === "pending" || stopped) && !plan.complete;
  const running = s.status === "running";
  const [switching, setSwitching] = useState(false);
  const initial = (): StageEdit => ({
    executor: s.executor, backend: s.backend ?? "", model: s.model ?? "", effort: s.effort ?? "",
    permission_mode: s.permission_mode ?? "", tests_by: s.tests_by ?? "", prompt: s.prompt ?? "",
  });
  const [ed, setEd] = useState<StageEdit>(initial);
  const key = JSON.stringify(initial());
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => setEd(initial()), [key]);
  const dirty = JSON.stringify(ed) !== key;
  const set = (k: keyof StageEdit, v: unknown) => setEd({ ...ed, [k]: v });
  const checkpoint = s.kind === "checkpoint";

  return (
    <section className="stage-panel" aria-label={`Stage ${s.id}`}>
      <header className="stage-panel-head">
        <div>
          <h4>{s.title || s.id}</h4>
          <p className="muted">
            {checkpoint ? "Checkpoint" : "Task"}, {humanize(s.status)}{s.started ? `, started ${ago(s.started, now)}` : ""}
            {s.attempts && s.attempts > 1 ? `, attempt ${s.attempts}` : ""}
          </p>
          {s.error && <p className="error">{s.error}</p>}
        </div>
        <div className="row">
          {running && <button className="btn" onClick={() => setSwitching(!switching)}
            title="Hand this stage's work to another agent (it continues from the worktree)">Switch agent</button>}
          {running && <button className="btn danger-ghost" onClick={() => act(() => api.plan(plan.id, "cancel", s.id))}
            title="Stop only this stage (Retry runs it again)">Cancel stage</button>}
          {live && <button className="btn" onClick={onOutput}>Show output</button>}
          {s.worktree && <button className="btn" onClick={() => act(() => api.open(s.worktree!))}
            title={`Open ${s.worktree} in your editor (Settings, General)`}>Open in editor</button>}
          <button className="icon-btn" onClick={onClose} aria-label="Close stage">×</button>
        </div>
      </header>
      {running && switching && (
        <SwitchAgent backends={backends} withExecutor={!checkpoint} executor={s.executor}
          initial={{ backend: s.backend ?? "", model: s.model ?? "", effort: s.effort ?? "" }}
          onCancel={() => setSwitching(false)}
          onSubmit={(v) => act(() => api.switchStage(plan.id, s.id, v)).then(() => setSwitching(false))} />
      )}

      {steps.length > 0 && (
        <div className="stage-steps">
          <span className="muted">Workflow steps</span>
          {steps.map((a) => (
            <button key={a.id} className={`btn step ${a.id === selected ? "selected" : ""}`} onClick={() => onSelect(a.id)}
              title={`Show the ${a.role} output`} aria-pressed={a.id === selected}>
              {a.role}{a.waiting ? ", stalled: pick an agent" : a.running ? ", running" : a.exit ? ", failed" : ", done"}
            </button>
          ))}
        </div>
      )}

      {(s.commits?.length ?? 0) > 0 && (
        <div className="stage-commits">
          <span className="muted">Commits</span>
          <ul className="mono small">{s.commits!.map((c) => <li key={c}>{c}</li>)}</ul>
        </div>
      )}

      <div className="stage-opts">
        {!checkpoint && (
          <label>Runs as
            <select disabled={!editable} value={ed.executor} onChange={(e) => set("executor", e.target.value)}>
              <option value="session">Interactive Claude session</option>
              <option value="headless">Headless backend</option>
            </select>
          </label>
        )}
        <AgentPicker disabled={!editable} backends={backends} defaultLabel="plan default" backendDefault="plan default"
          showBackend={ed.executor === "headless" || checkpoint}
          value={{ backend: ed.executor === "session" && !checkpoint ? "" : ed.backend ?? "", model: ed.model ?? "", effort: ed.effort ?? "" }}
          onChange={(p) => setEd({ ...ed, ...p })} />
        {ed.executor === "session" && !checkpoint && (
          <label>Permissions
            <select disabled={!editable} value={ed.permission_mode} onChange={(e) => set("permission_mode", e.target.value)}>
              <option value="">plan default (auto)</option>
              {["auto", "acceptEdits", "dontAsk", "bypassPermissions", "manual"].map((x) => <option key={x}>{x}</option>)}
            </select>
          </label>
        )}
        {!checkpoint && (s.steps ?? []).some((g) => g.some((x) => x.role === "tests")) && (
          <label title="Who writes the tests: the tests check, or the stage agent (the check audits)">Tests written by
            <select disabled={!editable} value={ed.tests_by} onChange={(e) => set("tests_by", e.target.value)}>
              <option value="">plan default</option>
              <option value="check">check</option>
              <option value="implementer">implementer</option>
            </select>
          </label>
        )}
        <div className="opt-steps">
          <span className="muted small">After the agent confirms completion: {(s.steps ?? []).map((g) => g.map((x) => x.name).join(" + ")).join(", then ") || "no steps"}
            {s.on_done === "ask" ? ", then waits for your OK" : ""}</span>
          <button className="btn" onClick={onSteps}>Change steps</button>
        </div>
      </div>
      {editable ? (
        <div className="set-actions">
          <button className="btn primary" disabled={!dirty} onClick={() => act(() => api.editStage(plan.id, s.id, ed))}>Save stage</button>
          {stopped && (
            <button className="btn" onClick={() => act(async () => {
              if (dirty) await api.editStage(plan.id, s.id, ed);
              await api.plan(plan.id, "retry", s.id);
            })}>{dirty ? "Save and retry" : "Retry"}</button>
          )}
          {dirty && <button className="btn" onClick={() => setEd(initial())}>Undo</button>}
        </div>
      ) : (
        <p className="muted small">{running ? "A running stage changes agent with Switch agent." : "Only stages that are not running nor done can be changed."}</p>
      )}

      {(editable || s.prompt) && <PromptDialog
        title={checkpoint ? "What the checks are asked" : "Prompt"}
        prompt={editable ? ed.prompt ?? "" : s.prompt ?? ""}
        onApply={editable ? (prompt) => set("prompt", prompt) : undefined}
      />}
    </section>
  );
}
