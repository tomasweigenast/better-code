import { useEffect, useMemo, useState } from "react";
import { useLive } from "./live";
import { useTheme } from "./theme";
import { Sidebar } from "./components/Sidebar";
import { ProjectView } from "./components/ProjectView";
import { Console } from "./components/Console";
import { NewSession } from "./components/NewSession";
import type { Agent } from "./types";

function readHash(): { project: string | null; agent: string | null } {
  const q = new URLSearchParams(window.location.hash.slice(1));
  return { project: q.get("project"), agent: q.get("agent") };
}

export function App() {
  const live = useLive();
  const th = useTheme();
  const [showAll, setShowAll] = useState(() => localStorage.getItem("bc.showAll") === "1");
  const [sel, setSel] = useState(readHash);
  const [creating, setCreating] = useState(false);

  useEffect(() => {
    const on = () => setSel(readHash());
    window.addEventListener("hashchange", on);
    return () => window.removeEventListener("hashchange", on);
  }, []);
  useEffect(() => localStorage.setItem("bc.showAll", showAll ? "1" : "0"), [showAll]);

  const go = (project: string | null, agent: string | null) => {
    const q = new URLSearchParams();
    if (project) q.set("project", project);
    if (agent) q.set("agent", agent);
    window.location.hash = q.toString();
  };

  const projects = useMemo(() => {
    const all = live.snap?.projects ?? [];
    return showAll ? all : all.filter((p) => p.active || p.root === sel.project);
  }, [live.snap, showAll, sel.project]);

  const project = projects.find((p) => p.root === sel.project) ?? projects[0] ?? null;
  const agent: Agent | null = project?.agents.find((a) => a.id === sel.agent) ?? null;

  return (
    <div className={`app ${agent ? "with-console" : ""}`}>
      <Sidebar
        projects={projects}
        current={project?.root ?? null}
        connected={live.connected}
        showAll={showAll}
        onShowAll={setShowAll}
        onSelect={(root) => go(root, null)}
        onNew={() => setCreating(true)}
        themePref={th.pref}
        onThemePref={th.setPref}
      />
      <main className="main">
        {live.error && !live.snap ? (
          <div className="empty">
            <h2>Can't reach the daemon</h2>
            <p>{live.error}. Start it with <code>bc daemon</code> or any <code>bc run</code>.</p>
          </div>
        ) : project ? (
          <ProjectView
            project={project}
            feed={live.feed}
            traces={live.traces}
            projects={live.snap?.projects ?? []}
            selected={agent?.id ?? null}
            showAll={showAll}
            onSelect={(id) => go(project.root, id === agent?.id ? null : id)}
            onNew={() => setCreating(true)}
            onChanged={live.refresh}
          />
        ) : live.snap ? (
          <div className="empty">
            <h2>No agents running</h2>
            <p>Start one here, or run <code>bc run</code> in a repository. Finished work shows up with "Show finished".</p>
            <button className="btn primary" onClick={() => setCreating(true)}>Start a session</button>
          </div>
        ) : (
          <div className="empty"><p>Connecting…</p></div>
        )}
      </main>
      {agent && project && (
        <Console key={agent.id} agent={agent} theme={th.theme} onClose={() => go(project.root, null)} onChanged={live.refresh} />
      )}
      {creating && (
        <NewSession
          suggestions={(live.snap?.projects ?? []).map((p) => p.root)}
          initial={project?.root ?? ""}
          onClose={() => setCreating(false)}
          onCreated={(dir, id) => {
            setCreating(false);
            live.refresh();
            window.setTimeout(() => go(dir, id), 400);
          }}
        />
      )}
    </div>
  );
}
