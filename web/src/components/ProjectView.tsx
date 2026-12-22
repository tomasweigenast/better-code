import { QuestionBox } from "./QuestionBox";
import { api } from "../api";
import { useEffect, useState, type ReactNode } from "react";
import type { Agent, BusEvent, Project } from "../types";
import type { Traces } from "../live";
import { ago, agentName, agentRole, agentState, badgeLabel, humanize, liveLine, stateLabel } from "../format";
import { Trace } from "./Trace";
import { PlanGraph } from "./PlanGraph";
import { Activity } from "./Activity";
import { SubagentGraph } from "./SubagentGraph";
import { Button, cx } from "../ui";
import { SectionBoundary } from "./SectionBoundary";
import { MemorySection } from "./memory/MemorySection";
import { Plus, Trash2 } from "lucide-react";

interface Props {
  project: Project;
  projects: Project[];
  connected: boolean;
  feed: BusEvent[];
  traces: Traces;
  selected: string | null;
  showAll: boolean;
  onSelect: (id: string) => void;
  onNew: () => void;
  onChanged: () => void;
}

function useNow(ms = 1000) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), ms);
    return () => window.clearInterval(id);
  }, [ms]);
  return now;
}

export function ProjectView({ project, projects, connected, feed, traces, selected, showAll, onSelect, onNew, onChanged }: Props) {
  const now = useNow();
  const [armClear, setArmClear] = useState(false);
  const { live, finished, kids } = splitAgents(project.agents, showAll);
  // Sessions outside plans that launched subagents get their own graph.
  const parents = live.filter((a) => !a.plan && a.kind !== "delegate" && (kids.get(a.id)?.length ?? 0) > 0);
  const current = project.plans.filter((p) => p.active || !p.complete);
  const done = project.plans.filter((p) => !p.active && p.complete);
  const loose = (project.questions ?? []).filter((q) => !q.plan);
  const running = project.agents.filter((a) => a.running).length;
  const waiting = project.agents.filter((a) => agentState(a) === "waiting").length + loose.filter((q) => !q.session).length;
  const clearFinished = async () => {
    for (const p of done) await api.plan(p.id, "delete").catch(() => {});
    setArmClear(false);
    onChanged();
  };

  return (
    <div className="project-view">
      <header className="phead">
        <div className="phead-title">
          <h1>{project.name}</h1>
          <p className="ppath mono" title={project.root}>{project.root}</p>
        </div>
        <div className="phead-side">
          <p className="pstats" aria-live="polite">
            <span>{running} running</span>
            {waiting > 0 && <span className="pwait"><span aria-hidden style={{ margin: "0 6px" }}>·</span>{waiting} waiting for you</span>}
          </p>
          <Button variant="primary" icon={<Plus size={15} aria-hidden />} onClick={onNew}>New session</Button>
        </div>
      </header>

      {loose.length > 0 && (
        <Block title="Questions" count={loose.length} tone="wait">
          {loose.map((q) => (
            <QuestionBox key={q.id} who={q.session ? `Session ${q.session}` : q.dir || q.id} q={q}
              onReply={async (r) => { await api.answer(q.id, r); onChanged(); }} />
          ))}
        </Block>
      )}

      {current.map((p) => (
        <Block key={p.id} plain>
          <PlanGraph plan={p} agents={project.agents} traces={traces} now={now} selected={selected} onSelect={onSelect} onChanged={onChanged} />
        </Block>
      ))}

      {parents.map((a) => (
        <Block key={`sub-${a.id}`} plain>
          <SubagentGraph root={a} kids={kids.get(a.id)!} traces={traces} now={now} selected={selected} onSelect={onSelect} />
        </Block>
      ))}

      <Block title="Agents" count={live.length} tone={waiting > 0 ? "wait" : undefined}>
        {live.length === 0 ? (
          <p className="muted block-empty">Nothing running in this project.</p>
        ) : (
          <ul className="lanes">
            {live.map((a) => (
              <Lane key={a.id} agent={a} kids={kids.get(a.id)} sel={selected} trace={traces[a.id]} now={now} selected={a.id === selected} onSelect={onSelect} />
            ))}
          </ul>
        )}
        {finished.length > 0 && (
          <details className="fold">
            <summary>Finished agents <span className="fold-count">{finished.length}</span></summary>
            <ul className="lanes">
              {finished.map((a) => (
                <Lane key={a.id} agent={a} kids={kids.get(a.id)} sel={selected} trace={traces[a.id]} now={now} selected={a.id === selected} onSelect={onSelect} />
              ))}
            </ul>
          </details>
        )}
      </Block>

      <Block title="Memory" count={project.memory_pending || undefined} tone={project.memory_pending ? "wait" : undefined}>
        <MemorySection root={project.root} scan={project.agents.find((a) => a.role === "memory-scan" && a.running)?.id} onOpenAgent={onSelect} bus={feed} connected={connected} selectedAgent={selected}
          onClearAgent={() => onSelect(selected ?? "")} />
      </Block>

      <Block title="Activity">
        <Activity feed={feed} project={project} projects={projects} onSelect={onSelect} />
      </Block>

      {done.length > 0 && (
        <Block plain>
          <details className="fold">
            <summary>Finished plans <span className="fold-count">{done.length}</span></summary>
            <div className="fold-body">
              <div className="clear-row">
                {armClear ? (
                  <>
                    <Button variant="danger" icon={<Trash2 size={14} aria-hidden />} onClick={clearFinished}>Delete {done.length} finished plans</Button>
                    <Button variant="ghost" onClick={() => setArmClear(false)}>Keep</Button>
                  </>
                ) : (
                  <Button variant="danger-ghost" size="sm" icon={<Trash2 size={13} aria-hidden />}
                    title="Removes their logs and worktrees; the bc/<plan>/* branches stay" onClick={() => setArmClear(true)}>
                    Clear plan history
                  </Button>
                )}
              </div>
              {done.map((p) => (
                <PlanGraph key={p.id} plan={p} agents={project.agents} traces={traces} now={now} selected={selected} onSelect={onSelect} onChanged={onChanged} />
              ))}
            </div>
          </details>
        </Block>
      )}
    </div>
  );
}

// Block is one titled section of the project page. Sections share one header
// row (title, count, actions) so the page reads as a list of the same parts.
function Block({ title, count, tone, actions, plain, children }: {
  title?: string; count?: number; tone?: "wait"; actions?: ReactNode; plain?: boolean; children: ReactNode;
}) {
  if (plain) return <section className="pblock pblock-plain"><SectionBoundary>{children}</SectionBoundary></section>;
  return (
    <section className="pblock">
      <header className="block-head">
        <h2 className="block-title">{title}</h2>
        {count !== undefined && <span className={cx("block-count", tone)}>{count}</span>}
        {actions && <div className="block-actions">{actions}</div>}
      </header>
      <SectionBoundary>{children}</SectionBoundary>
    </section>
  );
}

const liveOrder: Record<string, number> = { waiting: 0, working: 1, idle: 2 };

// splitAgents separates what is running or waiting for the user (waiting
// first) from what already finished (newest first). Finished agents are plan
// stages plus, with "Show finished", everything else. Delegations (workflow
// steps, bc delegate) are returned per parent, shown as cards under it.
function splitAgents(all: Agent[], showAll: boolean): { live: Agent[]; finished: Agent[]; kids: Map<string, Agent[]> } {
  const ids = new Set(all.map((a) => a.id));
  const isChild = (a: Agent) => a.kind === "delegate" && !!a.parent && ids.has(a.parent);
  const kids = new Map<string, Agent[]>();
  const live: Agent[] = [];
  const finished: Agent[] = [];
  for (const a of all) {
    if (isChild(a)) kids.set(a.parent!, [...(kids.get(a.parent!) ?? []), a]);
    else if (agentState(a) in liveOrder) live.push(a);
    else if (showAll || a.plan) finished.push(a);
  }
  live.sort((a, b) => liveOrder[agentState(a)] - liveOrder[agentState(b)]);
  const end = (a: Agent) => Date.parse(a.ended || a.started) || 0;
  finished.sort((a, b) => end(b) - end(a));
  return { live, finished, kids };
}

function Lane({ agent: a, kids, sel, trace, now, selected, onSelect }: {
  agent: Agent; kids?: Agent[]; sel: string | null; trace: number[] | undefined; now: number; selected: boolean; onSelect: (id: string) => void;
}) {
  const st = agentState(a);
  const phase = humanize(a.workflow || a.phase);
  return (
    <li>
      <button className={`lane s-${st} ${selected ? "selected" : ""} ${a.kind === "delegate" ? "child" : ""}`} onClick={() => onSelect(a.id)} aria-pressed={selected}>
        <span className="lane-state">
          <span className="sdot" />
          <span>{badgeLabel(a)}</span>
        </span>
        <span className="lane-main">
          <span className="lane-name" title={(a.command ?? []).join(" ")}>{agentName(a)}</span>
          <span className="lane-role">{agentRole(a)}{phase && st !== "waiting" ? `, ${phase}` : ""}</span>
          {a.running && liveLine(a.live, now) && <span className="lane-role mono">{liveLine(a.live, now)}</span>}
        </span>
        <Trace data={trace} state={st} />
        <span className="lane-meta">
          <span className="mono">{a.id}</span>
          <span>{ago(a.started, now)}</span>
        </span>
      </button>
      {kids && kids.length > 0 && (
        <div className="lane-kids">
          {kids.map((k) => {
            const ks = agentState(k);
            const t = ks === "working" ? "working" : ks === "failed" ? "failed" : ks === "waiting" ? "waiting" : "done";
            return (
              <button key={k.id} className={cx("lane-kid", `n-${t}`, k.id === sel && "selected")} onClick={() => onSelect(k.id)}
                title={`${k.role || "subagent"}: ${stateLabel[ks]}. Show its output`} aria-pressed={k.id === sel}>
                <span className="sdot" aria-hidden />{k.role || k.id}
              </button>
            );
          })}
        </div>
      )}
    </li>
  );
}
