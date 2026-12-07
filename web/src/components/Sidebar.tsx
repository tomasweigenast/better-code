import type { Project } from "../types";
import { agentState } from "../format";
import type { ThemePref } from "../theme";

interface Props {
  projects: Project[];
  current: string | null;
  connected: boolean;
  showAll: boolean;
  onShowAll: (v: boolean) => void;
  onSelect: (root: string) => void;
  onNew: () => void;
  settingsOpen: boolean;
  onSettings: () => void;
  themePref: ThemePref;
  onThemePref: (p: ThemePref) => void;
}

export function Sidebar({ projects, current, connected, showAll, onShowAll, onSelect, onNew, settingsOpen, onSettings, themePref, onThemePref }: Props) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <svg viewBox="0 0 32 32" width="26" height="26" aria-hidden>
          <rect width="32" height="32" rx="8" fill="var(--raise)" />
          <path d="M6 19h4l3-8 4 12 3-7h6" stroke="var(--wait)" strokeWidth="2.4" fill="none" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <div>
          <div className="brand-name">better-code</div>
          <div className={`conn ${connected ? "on" : ""}`}>{connected ? "Live" : "Reconnecting"}</div>
        </div>
      </div>

      <nav className="projects" aria-label="Projects">
        <h2 className="side-title">Projects</h2>
        {projects.length === 0 && <p className="side-empty">Nothing running right now.</p>}
        {projects.map((p) => {
          const running = p.agents.filter((a) => a.running).length;
          const waiting = p.agents.some((a) => agentState(a) === "waiting");
          return (
            <button
              key={p.root}
              className={`project ${p.root === current ? "current" : ""}`}
              onClick={() => onSelect(p.root)}
              title={p.root}
            >
              <span className={`pdot ${waiting ? "waiting" : running ? "working" : "quiet"}`} />
              <span className="pname">{p.name}</span>
              <span className="pcount">{running || ""}</span>
            </button>
          );
        })}
      </nav>

      <div className="side-foot">
        <label className="toggle">
          <input type="checkbox" checked={showAll} onChange={(e) => onShowAll(e.target.checked)} />
          <span>Show finished</span>
        </label>
        <button className="btn ghost wide" onClick={onNew}>New session</button>
        <button className={`btn ghost wide ${settingsOpen ? "active" : ""}`} onClick={onSettings} aria-current={settingsOpen ? "page" : undefined}>Settings</button>
        <div className="seg" role="radiogroup" aria-label="Theme">
          {(["system", "light", "dark"] as const).map((p) => (
            <button
              key={p}
              role="radio"
              aria-checked={themePref === p}
              className={themePref === p ? "on" : ""}
              onClick={() => onThemePref(p)}
            >
              {p === "system" ? "System" : p === "light" ? "Light" : "Dark"}
            </button>
          ))}
        </div>
      </div>
    </aside>
  );
}
