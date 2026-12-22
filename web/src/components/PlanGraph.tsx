import { useEffect, useMemo, useState, type MouseEvent as RMouseEvent } from "react";
import { createPortal } from "react-dom";
import { drawerSlot, useDrawerSlot } from "../drawerSlot";
import { QuestionBox } from "./QuestionBox";
import { Trace } from "./Trace";
import { StagePanel, MultiEdit } from "./StagePanel";
import { StepsEditor } from "./StepsEditor";
import { PlanSettings } from "./PlanSettings";
import { api } from "../api";
import { Canvas, type Rect } from "./Canvas";
import { groupStages, layoutGraph, routeKey, type Group, type LNode, type Pt } from "./planLayout";
import { fitSteps } from "./stepFit";
import { Chip, CommitChip, StatusIcon, worstTone, type Tone } from "./GraphCards";
import { Bot, Button, CirclePause, Ellipsis, IconButton, Menu, Settings2, Terminal } from "../ui";
import type { Agent, FinishStep, PlanView, StageView } from "../types";
import type { Traces } from "../live";
import { humanize, liveLine, money } from "../format";
import { allow, deny } from "./LivePanel";
import { closeAgent } from "../nav";

export const NODE_W = 240; // one stage card (and a group card) is this wide
const ROW_BASE = 54; // a stage: 14px padding + 40px name and agent lines
const ROW_CHIPS = 24; // its steps as chips: 2px gap + 22px row
const ROW_ACT = 26; // the extra line for a trace or actions: 2px gap + 24px row // the extra line for a trace or actions
const ROW_SEP = 1;
const CARD_EDGE = 2; // card borders
const ROW_GAP = 20; // between cards in one column
const STEPS_W = 202; // room for chips in a row: card 240, minus paddings and the icon column

const FIN = "__fin"; // the finish column as one layout card, fed by the sinks
const FIN_LABEL: Record<string, string> = {
  handoff: "Hand off", merge: "Merge", tests: "Tests and build", push: "Push", pr: "Pull request", clean: "Clean up",
};

type Panel = { kind: "settings" } | { kind: "steps"; id: string } | { kind: "stage"; id: string } | { kind: "multi" } | null;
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

function finTone(f: FinishStep): Tone {
  switch (f.status) {
    case "sent": return "working";
    case "done": return "done";
    case "failed": return "failed";
    case "skipped": return "stopped";
    default: return "pending";
  }
}

function tone(s: StageView): Tone {
  if (s.phase === "awaiting_approval" || s.phase === "awaiting_checks" || s.ask || s.question || s.live?.permission) return "waiting";
  switch (s.status) {
    case "running": return "working";
    case "done": return "done";
    case "failed": case "blocked": return "failed";
    case "interrupted": case "cancelled": return "stopped";
    default: return "pending";
  }
}

// commitTone is the state of a stage's commit step.
function commitTone(s: StageView): Tone {
  if (s.phase === "committing") return "working";
  if (s.status === "done") return "done";
  if (s.status === "failed" || s.status === "blocked") return "failed";
  return "pending";
}

function stepTone(a?: Agent): Tone {
  if (!a) return "pending";
  if (a.running) return "working";
  if (a.exit || a.verdict === "fail") return "failed";
  return a.verdict === "fix" ? "fix" : "done";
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

function elapsed(s: StageView, now: number): string {
  if (!s.started) return "";
  const end = s.ended ? Date.parse(s.ended) : now;
  const secs = Math.max(0, Math.round((end - Date.parse(s.started)) / 1000));
  return secs < 60 ? `${secs}s` : `${Math.floor(secs / 60)}m ${secs % 60}s`;
}

// agentLine is the short line under a stage's name: where it runs, then model
// and effort. The backend shows only when it is not Claude; the full text is the title.
const agentLine = (s: StageView) => {
  if (s.kind === "checkpoint") return { text: "checkpoint", title: "checkpoint" };
  const text = [s.backend && s.backend !== "claude" ? s.backend : "", s.model || "default model", s.effort ?? ""].filter(Boolean).join(" · ");
  return { text, title: agentInfo(s) };
};

const agentInfo = (s: StageView) =>
  s.kind === "checkpoint" ? "checkpoint"
    : `${s.executor}${s.backend ? `, ${s.backend}` : ""}${s.model ? `/${s.model}` : ""}${s.effort ? ` ${s.effort}` : ""}`;

// stageStatus is the word for the stage's state (the icon shows it too).
function stageStatus(s: StageView): string {
  if (s.ask) return "Needs your answer";
  if (s.live?.permission) return `Needs permission: ${s.live.permission.tool}`;
  if (s.status === "running" && s.phase === "waiting_confirmation") return "Waiting for agent confirmation";
  return humanize(s.phase && s.status === "running" ? s.phase : s.status);
}

export function PlanGraph({ plan, agents, traces, now, selected, onSelect, onChanged }: {
  plan: PlanView; agents: Agent[]; traces: Traces; now: number; selected: string | null;
  onSelect: (id: string) => void; onChanged: () => void;
}) {
  const [err, setErr] = useState<string | null>(null);
  // Plan settings open by default until the plan starts: configure, then start.
  const [panel, setPanelState] = useState<Panel>(() => (!plan.started && !plan.complete ? { kind: "settings" } : null));
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [armDelete, setArmDelete] = useState(false);
  const [more, setMore] = useState(false);
  const live = new Set(agents.map((a) => a.id));
  const stageById = useMemo(() => new Map(plan.stages.map((s) => [s.id, s])), [plan.stages]);

  // Only one panel of the page is open at a time, and the console drawer is
  // never open next to one: opening a panel closes the drawer, and opening
  // the drawer closes the panel.
  const setPanel = (p: Panel) => {
    setPanelState(p);
    if (p && selected) closeAgent();
  };
  useEffect(() => {
    if (selected) setPanelState(null);
  }, [selected]);
  // The panel lives in the drawer: this plan owns the drawer while its panel is open.
  const slot = useDrawerSlot();
  const panelOpen = panel !== null;
  useEffect(() => {
    if (panelOpen) drawerSlot.setOwner(plan.id);
    else if (drawerSlot.getOwner() === plan.id) drawerSlot.setOwner(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [panelOpen, plan.id]);
  useEffect(() => {
    if (panelOpen && slot.owner !== null && slot.owner !== plan.id) setPanelState(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [slot.owner]);
  useEffect(() => () => {
    if (drawerSlot.getOwner() === plan.id) drawerSlot.setOwner(null);
  }, [plan.id]);

  // Workflow steps (review, tests, fix...) run as child agents of the stage session.
  const stepsOf = (st: StageView) => st.session ? agents.filter((a) => a.kind === "delegate" && a.parent === st.session) : [];
  // Planned checks show as dimmed chips only while the stage has not run them;
  // a finished stage shows the checks that ran, nothing else.
  const planned = (st: StageView) => {
    if (st.status !== "pending" && st.status !== "running") return [];
    return st.steps?.length ? st.steps.flat().map((x) => x.name) : st.checks ?? [];
  };
  const commits = plan.finish_cfg.includes("commit");
  const hasCommit = (st: StageView) => commits && st.kind !== "checkpoint";
  const slotsOf = (st: StageView): StepSlot[] => {
    const all = stepSlots(st.id, stepsOf(st), planned(st));
    return hasCommit(st) ? [...all, { key: `step-${st.id}-__commit`, name: "commit", runs: [], ghost: false, commit: true }] : all;
  };
  const fin = finishRows(plan);
  // The finish steps are one grouped card under the sinks, one row each.
  const finInfo = fin.map((f) => {
    const isHandoff = f.name === "handoff";
    const merged = Object.entries(f.merged ?? {});
    const url = f.name === "pr" && f.note?.startsWith("http") ? f.note : "";
    const canAct = plan.complete && !isHandoff && (f.status === "sent" || f.status === "failed" || f.status === "pending");
    const canResend = plan.complete && isHandoff && f.status !== "skipped";
    const word = f.status === "sent" ? (isHandoff ? "Sent" : "In the main session's hands") : humanize(f.status);
    const target = plan.handoff || plan.main_session;
    const sub = isHandoff
      ? (f.status === "failed" && f.note ? f.note : target ? `to session ${target}` : "to a new session")
      : f.name === "merge" && merged.length ? `${merged.filter(([, v]) => v).length} of ${merged.length} branches in`
        : url ? "" : f.note ?? "";
    const short = [word, sub].filter(Boolean).join(" · ");
    const full = [short, f.note, ...merged.map(([b, v]) => `${v ? "✓" : "·"} ${b}`)].filter(Boolean).join("\n");
    return { f, isHandoff, merged, url, canAct, canResend, acts: !!url || canResend || canAct, t: finTone(f), word, short, full };
  });
  const finRowsH = finInfo.map((x) => ROW_BASE + (x.acts ? ROW_ACT : 0));
  const finH = fin.length ? 2 * CARD_EDGE + finRowsH.reduce((a, h) => a + h, 0) + (fin.length - 1) * ROW_SEP : 0;

  // Stages with the same dependencies and dependents share one card.
  const groups = useMemo(() => groupStages(plan.stages.map((s) => ({ id: s.id, deps: s.depends_on ?? [] }))),
    [plan.stages]);
  const rowH = (st: StageView) => {
    const trace = st.status === "running" && !!st.session;
    const acts = actionsOf(st, live).length > 0;
    const chips = slotsOf(st).length > 0 || st.on_done === "ask";
    return ROW_BASE + (chips ? ROW_CHIPS : 0) + (trace || acts ? ROW_ACT : 0);
  };
  const cardH = (g: Group) => g.members.reduce((h, id) => h + rowH(stageById.get(id)!), 0) +
    (g.members.length - 1) * ROW_SEP + 2 * CARD_EDGE;
  const dependedOn = new Set(plan.stages.flatMap((s) => s.depends_on ?? []));
  const sinks = groups.filter((g) => !dependedOn.has(g.members[0]));
  const cards: LNode[] = groups.map((g) => ({ id: g.id, deps: g.deps, h: cardH(g) }));
  if (fin.length) cards.push({ id: FIN, deps: sinks.map((g) => g.id), h: finH });
  const shape = JSON.stringify([cards, fin.map((f) => f.name)]);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const auto = useMemo(() => layoutGraph(cards, NODE_W, ROW_GAP), [shape]);

  const cardPos = (id: string): Pt => auto.pos[id];
  const groupOf = new Map(groups.flatMap((g) => g.members.map((m) => [m, g] as const)));
  // Top of each stage row inside its card (content coordinates).
  const rowTop = new Map<string, number>();
  for (const g of groups) {
    const p = cardPos(g.id);
    let y = p.y + CARD_EDGE;
    for (const id of g.members) {
      rowTop.set(id, y);
      y += rowH(stageById.get(id)!) + ROW_SEP;
    }
  }
  const finIndex = new Map(fin.map((f, i) => [f.name, i]));
  const width = Math.max(NODE_W, ...Object.values(auto.pos).map((p) => p.x + NODE_W));
  const height = Math.max(0, ...cards.map((c) => auto.pos[c.id].y + c.h));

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
  const running = plan.stages.filter((s) => s.status === "running").length;
  const handoffLive = !!plan.handoff && agents.some((a) => a.id === plan.handoff && a.running);
  const handoffFail = fin.find((f) => f.name === "handoff" && f.status === "failed");
  // Sessions of the project that can take the finish steps instead.
  const takers = agents.filter((a) => a.kind === "session" && a.running && !a.plan);

  const openBetween = (id: string) => setPanel(panel?.kind === "steps" && panel.id === id ? null : { kind: "steps", id });
  const togglePick = (id: string) => {
    const next = new Set(picked);
    if (!next.delete(id)) next.add(id);
    setPicked(next);
  };

  // Esc drops the selection first, then closes the open panel.
  const open = panel !== null || picked.size > 0;
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (picked.size) setPicked(new Set());
      else setPanelState(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, picked]);

  // The card of the agent shown in the drawer is kept in view.
  let reveal: Rect | null = null;
  const at = (id: string, w: number, h: number) => {
    const p = cardPos(groupOf.get(id)!.id);
    return { x: p.x, y: rowTop.get(id)!, w, h };
  };
  for (const st of plan.stages) {
    if (!selected || !groupOf.has(st.id)) continue;
    if (st.session === selected) reveal = at(st.id, NODE_W, rowH(st));
    else if (stepsOf(st).some((a) => a.id === selected)) reveal = at(st.id, NODE_W, rowH(st));
  }
  if (selected && selected === plan.handoff && finIndex.has("handoff")) {
    const p = cardPos(FIN);
    reveal = { x: p.x, y: p.y, w: NODE_W, h: finH };
  }

  // Auto fit keeps the first card that needs attention in view when the graph
  // is larger than the viewport at its floor.
  const focusStage = plan.stages.find((st) => ["waiting", "working", "failed"].includes(tone(st)));
  const focus = focusStage ? at(focusStage.id, NODE_W, rowH(focusStage)) : null;
  const panelStage = panel && "id" in panel && panel.kind !== "steps" ? stageById.get(panel.id) : undefined;
  const betweenStage = panel?.kind === "steps" ? stageById.get(panel.id) : undefined;
  const showSettings = panel?.kind === "settings" && !plan.complete;
  const edgeFrom = (g: Group) => g.members[0];

  // Edges: one per pair of cards, from the source's right edge to the target's
  // left edge, through the lanes the layout kept free for long ones.
  const edge = (from: string, to: string, fromCard: Group | undefined, toCard: Group | undefined, cls: string, key: string, hit?: () => void) => {
    const a = cardPos(from), b = cardPos(to);
    const ha = from === FIN ? finH : cardH(fromCard!), hb = to === FIN ? finH : cardH(toCard!);
    const x1 = a.x + NODE_W, y1 = a.y + ha / 2, x2 = b.x, y2 = b.y + hb / 2;
    const d = edgePath(x1, y1, x2, y2, auto.routes[routeKey(from, to)]);
    return (
      <g key={key}>
        <path d={d} className={cls} markerEnd="url(#arrow)" />
        {hit && <path d={d} className="edge-hit" onClick={hit} />}
      </g>
    );
  };
  const groupById = new Map(groups.map((g) => [g.id, g]));
  const groupTone = (g: Group) => worstTone(g.members.map((id) => tone(stageById.get(id)!)));

  return (
    <div className="plan">
      <PlanHead plan={plan} running={running} fin={fin.length} armDelete={armDelete} setArmDelete={setArmDelete}
        more={more} setMore={setMore} panel={panel} setPanel={setPanel} onStart={() => plain("start")}
        onCancel={() => plain("cancel")} onDelete={() => act(() => api.plan(plan.id, "delete"))} />
      {err && <p className="error">{err}</p>}
      {!err && handoffFail?.note && <p className="error">Hand off failed: {handoffFail.note}</p>}
      {plan.stages.filter((s) => s.ask).map((s) => (
        <QuestionBox key={s.ask!.id} who={s.title || s.id} q={s.ask!} onReply={(r) => act(() => api.answer(s.ask!.id, r))} />
      ))}
      {picked.size > 0 && (
        <div className="plan-picked" role="status">
          <span>{picked.size} selected</span>
          <Button size="sm" onClick={() => setPanel({ kind: "multi" })}>Set agent</Button>
          <Button size="sm" variant="ghost" onClick={() => setPicked(new Set())}>Clear selection</Button>
          <span className="muted">Shift or ⌘ + click a stage to add or remove it.</span>
        </div>
      )}
      <div className="plan-body">
        {plan.stages.length === 0 ? (
          <p className="muted plan-empty">This plan has no stages yet.</p>
        ) : (
          <Canvas width={width} height={height} label={`Stages of ${plan.title || plan.id}`} reveal={reveal} focus={focus}
            onBackgroundClick={() => setPicked(new Set())}>
            <svg className="edges" width={width} height={height} aria-hidden>
              <defs>
                <marker id="arrow" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                  <path d="M0,0 L8,4 L0,8 z" className="arrow-head" />
                </marker>
              </defs>
              {groups.flatMap((h) => h.deps.map((gid) => {
                const g = groupById.get(gid)!;
                const cls = `edge e-${groupTone(g)} ${panel?.kind === "steps" && groupOf.get(panel.id)?.id === gid ? "edge-sel" : ""}`;
                return edge(gid, h.id, g, h, cls, `${gid}-${h.id}`, () => openBetween(edgeFrom(g)));
              }))}
              {fin.length > 0 && sinks.map((g) => edge(g.id, FIN, g, undefined, `edge e-${groupTone(g)}`, `fin-${g.id}`))}
            </svg>

            {groups.map((g) => {
              const p = cardPos(g.id);
              return (
                <div key={g.id} className="gh-card" style={{ left: p.x, top: p.y, width: NODE_W, height: cardH(g) }}>
                  {g.members.map((id) => {
                    const st = stageById.get(id)!;
                    return (
                      <StageRow key={id} s={st} now={now} live={live} traces={traces}
                        slots={slotsOf(st)} selected={selected} onSelect={onSelect} picked={picked.has(id)}
                        focus={panel?.kind === "stage" && panel.id === id} onStage={(e) => stageClick(st, e)}
                        onSteps={() => openBetween(id)} onAct={act} onPlain={plain} />
                    );
                  })}
                </div>
              );
            })}

            {fin.length > 0 && (() => {
              const p = cardPos(FIN);
              return (
                <div className="gh-card gh-fin" style={{ left: p.x, top: p.y, width: NODE_W, height: finH }}>
                  {finInfo.map((x) => {
                    const { f, isHandoff, url, canAct, canResend, acts, t, word, short, full, merged } = x;
                    return (
                      <div key={f.name} className={`gh-row fin-row t-${t} ${isHandoff && plan.handoff === selected ? "selected" : ""}`} data-fin={f.name}>
                        <button type="button" className="gh-main" disabled={!(isHandoff && handoffLive)}
                          onClick={() => isHandoff && plan.handoff && onSelect(plan.handoff)} title={full}>
                          <span className="gh-line">
                            <StatusIcon tone={t} word={word} />
                            <span className="gh-name">{FIN_LABEL[f.name] ?? f.name}</span>
                            {f.name === "merge" && merged.length > 0 && (
                              <span className="fin-branches" aria-hidden>
                                {merged.map(([b, v]) => <span key={b} className={`bdot ${v ? "in" : ""}`} title={b} />)}
                              </span>
                            )}
                          </span>
                          <span className="gh-sub" title={full}><span className="gh-sub-text">{short}</span></span>
                        </button>
                        {acts && (
                          <div className="gh-l4">
                            <span className="spacer" />
                            {url && <a className="btn sm" href={url} target="_blank" rel="noreferrer">Open PR</a>}
                            {canResend && (f.status !== "done" || !handoffLive) && <>
                              {(plan.handoff || plan.main_session) && (
                                <Button size="sm" onClick={() => plain("handoff")} title={`Send the finish steps to session ${plan.handoff || plan.main_session} again`}>Resend</Button>
                              )}
                              <Menu label="Send the finish steps to"
                                trigger={<Button size="sm" title="Choose the session that gets the finish steps">Send to…</Button>}
                                items={[
                                  ...takers.map((a) => ({ label: a.name ? `${a.name} (${a.id})` : `Session ${a.id}`, onSelect: () => plain("handoff", "", a.id) })),
                                  ...(takers.length ? [{ kind: "separator" as const }] : []),
                                  { label: "New session", onSelect: () => plain("handoff", "", "new") },
                                ]} />
                            </>}
                            {canAct && <>
                              <Button size="sm" variant="ok" onClick={() => plain("step", f.name, "done")}
                                title={`Mark ${f.name} done${f.name === "merge" ? " (checked in git)" : ""}`}>Done</Button>
                              <Button size="sm" onClick={() => plain("step", f.name, "skipped")} title={`Skip ${f.name}`}>Skip</Button>
                            </>}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              );
            })()}
          </Canvas>
        )}
        {panel && slot.owner === plan.id && slot.host && createPortal(
          <>
            {showSettings && (
              <PlanSettings plan={plan} onClose={() => setPanel(null)} act={act}
                onStart={!plan.started ? () => { setPanel(null); plain("start"); } : undefined} />
            )}
            {betweenStage && (
              <StepsEditor key={betweenStage.id} plan={plan} from={betweenStage}
                next={plan.stages.filter((x) => (x.depends_on ?? []).includes(betweenStage.id))}
                onClose={() => setPanel(null)} act={act} />
            )}
            {panelStage && panel?.kind === "stage" && (
              <StagePanel key={panelStage.id} plan={plan} stage={panelStage} now={now} live={!!panelStage.session && live.has(panelStage.session)}
                steps={panelStage.session ? agents.filter((a) => a.kind === "delegate" && a.parent === panelStage.session) : []}
                selected={selected} onSelect={onSelect} onSteps={() => openBetween(panelStage.id)}
                onOutput={() => panelStage.session && onSelect(panelStage.session)} onClose={() => setPanel(null)} act={act} />
            )}
            {panel?.kind === "multi" && (
              <MultiEdit key={[...picked].join()} plan={plan} stages={plan.stages.filter((s) => picked.has(s.id))}
                onClose={() => setPanel(null)} act={act} />
            )}
          </>,
          slot.host,
        )}
      </div>
    </div>
  );

  function stageClick(st: StageView, e: RMouseEvent) {
    if (e.shiftKey || e.metaKey || e.ctrlKey) {
      togglePick(st.id);
      return;
    }
    setPicked(new Set());
    const isLive = !!st.session && live.has(st.session);
    // A live stage opens in the drawer (its prompt and options); any other
    // stage opens its detail here.
    if (isLive) {
      setPanelState(null);
      onSelect(st.session!);
      return;
    }
    setPanel(panel?.kind === "stage" && panel.id === st.id ? null : { kind: "stage", id: st.id });
  }
}

// actionsOf lists the buttons a stage row shows: answers to what it is waiting for, and retry.
function actionsOf(s: StageView, live: Set<string>): ("allow" | "approve" | "retry")[] {
  const out: ("allow" | "approve" | "retry")[] = [];
  if (s.status === "running" && s.session && s.live?.permission && live.has(s.session)) out.push("allow");
  if (s.status === "running" && s.phase === "awaiting_approval") out.push("approve");
  if (["failed", "cancelled", "interrupted", "blocked"].includes(s.status)) out.push("retry");
  return out;
}

// StageRow is one stage inside its card: status, name, duration, agent,
// steps as chips, and the buttons it needs.
function StageRow({ s, now, live, traces, slots, selected, onSelect, picked, focus, onStage, onSteps, onAct, onPlain }: {
  s: StageView; now: number; live: Set<string>; traces: Traces; slots: StepSlot[];
  selected: string | null; onSelect: (id: string) => void; picked: boolean; focus: boolean;
  onStage: (e: RMouseEvent) => void; onSteps: () => void;
  onAct: (fn: () => Promise<unknown>) => Promise<void>; onPlain: (action: string, stage?: string, text?: string) => Promise<void>;
}) {
  const t = tone(s);
  const hasLive = !!s.session && live.has(s.session);
  const acts = actionsOf(s, live);
  const trace = s.status === "running" && !!s.session;
  const line = s.status === "running" ? liveLine(s.live, now) : "";
  const commitCount = s.commits?.length ?? 0;
  const { shown, hidden } = fitSteps(slots.map((sl) => {
    const last = sl.runs[sl.runs.length - 1];
    const runs = sl.commit ? commitCount : sl.runs.length;
    return {
      sl, label: sl.name + (runs > 1 ? ` ×${runs}` : ""),
      tone: sl.commit ? commitTone(s) : sl.ghost ? "pending" as const : stepTone(last),
      plain: sl.commit, selected: !!last && last.id === selected,
    };
  }), s.on_done === "ask" ? STEPS_W - 15 : STEPS_W);
  const commitTitle = (() => {
    const ct = commitTone(s);
    if (ct === "working") return "commit: committing";
    if (s.status === "done") return `commit: ${commitCount ? s.commits!.join("\n") : "nothing to commit"}`;
    return "commit: bc commits the stage once it is approved";
  })();
  const stepChip = (sl: StepSlot) => {
    const last = sl.runs[sl.runs.length - 1];
    if (sl.commit) return <CommitChip key={sl.key} tone={commitTone(s)} runs={commitCount} title={commitTitle} onClick={onStage} />;
    if (sl.ghost) return (
      <Chip key={sl.key} tone="pending" title={`${sl.name} runs after this stage's turn. Click to change the steps`} onClick={onSteps}>{sl.name}</Chip>
    );
    const verdict = last.running ? "running" : last.exit ? "failed" : last.verdict === "fix" ? "sent fixes back" : "passed";
    const tt = stepTone(last);
    return (
      <Chip key={sl.key} tone={tt} pressed={last.id === selected} title={`${sl.name}: ${verdict}${sl.runs.length > 1 ? `, run ${sl.runs.length} times` : ""}. Show its output`}
        label={`${sl.name}, ${verdict}`} onClick={() => onSelect(last.id)}>
        {sl.name}{sl.runs.length > 1 ? ` ×${sl.runs.length}` : ""}
      </Chip>
    );
  };
  return (
    <div className={`gh-row has-tool t-${t} ${focus ? "focus" : ""} ${picked ? "picked" : ""} ${hasLive && s.session === selected ? "selected" : ""}`} data-stage={s.id}>
      <button type="button" className="gh-main" onClick={onStage} aria-expanded={focus} aria-pressed={picked || undefined}
        title={`${s.error || s.title || s.id}\nShift or ⌘ + click to select`}>
        <span className="gh-line">
          <StatusIcon tone={t} word={stageStatus(s)} />
          <span className="gh-name">{s.title || s.id}</span>
          {s.started && <span className="gh-time">{elapsed(s, now)}</span>}
        </span>
        <span className="gh-sub" title={agentLine(s).title}>
          {s.kind === "checkpoint" ? null : s.executor === "session"
            ? <Terminal size={12} strokeWidth={2.2} aria-label="Interactive session" />
            : <Bot size={12} strokeWidth={2.2} aria-label="Headless run" />}
          <span className="gh-sub-text">{agentLine(s).text}{s.attempts && s.attempts > 1 ? ` · attempt ${s.attempts}` : ""}</span>
        </span>
      </button>
      <IconButton className="gh-tool" size="sm" label={`Steps after ${s.title || s.id}`} icon={<Settings2 size={13} aria-hidden />} onClick={onSteps} />
      {(slots.length > 0 || s.on_done === "ask") && (
        <div className="gh-steps">
          {shown.map((x) => stepChip(x.sl))}
          {hidden.length > 0 && <button type="button" className="gh-chip gh-more" onClick={onStage}
            title={`${hidden.length} more: ${hidden.map((x) => x.label).join(", ")}. Open the stage`}>+{hidden.length}</button>}
          {s.on_done === "ask" && (
            <span className="gh-ask" role="img" aria-label="Waits for your OK before the next stage" title="Waits for your OK before the next stage">
              <CirclePause size={12} strokeWidth={2.4} aria-hidden />
            </span>
          )}
        </div>
      )}
      {(trace || acts.length > 0) && (
        <div className="gh-l4">
          {trace && !acts.length && <Trace data={traces[s.session!]} state={t === "waiting" ? "waiting" : "working"} />}
          {line && <span className="gh-live mono" title={s.live?.permission?.summary || s.live?.todos?.current}>{line}</span>}
          <span className="spacer" />
          {acts.includes("allow") && <>
            <Button size="sm" variant="ok" onClick={() => onAct(() => allow(s.session!))} title={s.live?.permission?.summary || "Allow"}>Allow</Button>
            <Button size="sm" onClick={() => onAct(() => deny(s.session!))}>Deny</Button>
          </>}
          {acts.includes("approve") && <>
            <Button size="sm" variant="ok" onClick={() => onPlain("approve", s.id)} title="Approve this stage">Approve</Button>
            <Button size="sm" onClick={() => onPlain("reject", s.id)} title="Reject this stage">Reject</Button>
          </>}
          {acts.includes("retry") && <Button size="sm" onClick={() => onPlain("retry", s.id)}>Retry</Button>}
        </div>
      )}
    </div>
  );
}

// PlanHead: title, description (two lines, "more"), summary, and the plan's
// actions. Secondary actions live in a menu.
function PlanHead({ plan, running, fin, armDelete, setArmDelete, more, setMore, panel, setPanel, onStart, onCancel, onDelete }: {
  plan: PlanView; running: number; fin: number; armDelete: boolean; setArmDelete: (v: boolean) => void;
  more: boolean; setMore: (v: boolean) => void; panel: Panel; setPanel: (p: Panel) => void;
  onStart: () => void; onCancel: () => void; onDelete: () => void;
}) {
  const long = (plan.description?.length ?? 0) > 140;
  const status = plan.finished || (plan.complete && !fin) ? "Finished" : plan.complete ? "Stages done, finishing"
    : plan.started ? `Running${running ? `, ${running} at once` : ""}` : "Not started";
  const settingsOpen = panel?.kind === "settings";
  return (
    <div className="plan-head">
      <div className="plan-title">
        <h3>{plan.title || plan.id}{plan.title && <span className="plan-id mono">{plan.id}</span>}</h3>
        {plan.description && <p className={`plan-desc ${long && !more ? "clamp" : ""}`}>{plan.description}</p>}
        {long && (
          <button type="button" className="plan-more" onClick={() => setMore(!more)} aria-expanded={more}>
            {more ? "Show less" : "Show more"}
          </button>
        )}
        <p className="muted plan-summary">
          {status}, {plan.summary}
          {!plan.complete ? `, max ${plan.max_parallel} at once` : ""}{plan.on_done === "ask" && !plan.complete ? ", confirms each stage" : ""}
          {plan.cost ? `, ${money(plan.cost)}` : ""}
        </p>
      </div>
      <div className="plan-actions">
        {!plan.complete && (
          <Button aria-expanded={settingsOpen} className={`is-toggle ${settingsOpen ? "is-open" : ""}`}
            onClick={() => setPanel(settingsOpen ? null : { kind: "settings" })}
            title="Stages at once, stage defaults, check agents and steps">Settings</Button>
        )}
        {!plan.started && !plan.complete && <Button variant="primary" onClick={onStart}>Start plan</Button>}
        {plan.active && !plan.complete && <Button variant="danger-ghost" onClick={onCancel}>Cancel plan</Button>}
        {!(plan.started && !plan.complete) && (
          <Menu label="More plan actions" align="end" trigger={
            <IconButton size="sm" label="More plan actions" icon={<Ellipsis size={16} aria-hidden />} />
          } items={[
            { label: "Delete plan…", danger: true, onSelect: () => setArmDelete(true) },
          ]} />
        )}
      </div>
      {armDelete && (
        <div className="plan-confirm" role="alertdialog" aria-label="Delete plan">
          <p>Delete this plan? Its logs and worktrees go; the bc/{plan.id}/* branches stay.</p>
          <div className="row">
            <Button variant="danger" onClick={onDelete}>Delete for good</Button>
            <Button onClick={() => setArmDelete(false)}>Keep</Button>
          </div>
        </div>
      )}
    </div>
  );
}

// edgePath curves from one card to the next, running straight through the
// lanes (via) the layout left free in the columns in between.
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
