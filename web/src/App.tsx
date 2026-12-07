import { useEffect, useMemo, useState } from "react";
import { useLive } from "./live";
import { useTheme } from "./theme";
import { Sidebar } from "./components/Sidebar";
import { ProjectView } from "./components/ProjectView";
import { Console } from "./components/Console";
import { NewSession } from "./components/NewSession";
import { Settings, SETTINGS_TABS, type SettingsTab } from "./components/Settings";
import type { Agent } from "./types";

function readHash(): { project: string | null; agent: string | null; settings: SettingsTab | null } {
  const q = new URLSearchParams(window.location.hash.slice(1));
  const t = q.get("settings");
  const settings = t === null ? null : (SETTINGS_TABS as readonly string[]).includes(t) ? (t as SettingsTab) : "general";
  return { project: q.get("project"), agent: q.get("agent"), settings };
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
  const agent: Agent | null = sel.settings ? null : project?.agents.find((a) => a.id === sel.agent) ?? null;

  return (
    <div className={`app ${agent ? "with-console" : ""}`}>
      <Sidebar
        projects={projects}
        current={sel.settings ? null : project?.root ?? null}
        connected={live.connected}
        showAll={showAll}
        onShowAll={setShowAll}
        onSelect={(root) => go(root, null)}
        onNew={() => setCreating(true)}
        settingsOpen={sel.settings !== null}
        onSettings={() => (window.location.hash = "settings=general")}
        themePref={th.pref}
        onThemePref={th.setPref}
      />
      <main className="main">
        {sel.settings ? (
          <Settings tab={sel.settings} onTab={(t) => (window.location.hash = `settings=${t}`)} />
        ) : live.error && !live.snap ? (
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
