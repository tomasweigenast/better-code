import type { ReactNode } from "react";
import { Eye, EyeOff, Monitor, Moon, Plus, Settings as SettingsIcon, Sun } from "lucide-react";
import type { Project } from "../types";
import { agentState } from "../format";
import type { ThemePref } from "../theme";
import { Button, IconButton, Switch, Tooltip, cx } from "../ui";

// SideBadge is a second, quieter counter on a project row (for example
// memory proposals waiting for review). Rows without one show nothing.
export interface SideBadge { count: number; title: string }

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
  /** Optional second counter per project root. */
  badges?: Record<string, SideBadge>;
}

const THEMES: { value: ThemePref; label: string; icon: ReactNode }[] = [
  { value: "system", label: "Follow the system theme", icon: <Monitor size={15} aria-hidden /> },
  { value: "light", label: "Light theme", icon: <Sun size={15} aria-hidden /> },
  { value: "dark", label: "Dark theme", icon: <Moon size={15} aria-hidden /> },
];

// initials of a project name, for the icon rail: "billing-api" -> "BA".
export function initials(name: string): string {
  const parts = name.split(/[\s_.-]+/).filter(Boolean);
  const s = (parts.length > 1 ? parts.map((p) => p[0]).slice(0, 2).join("") : name.slice(0, 2)).toUpperCase();
  return s || "?";
}

// Sidebar lists the projects, the view toggles and the settings. Under the
// agent drawer the App adds class `rail` to .app: the same elements then show
// as an icon rail (initials and status dots, names in tooltips).
export function Sidebar({
  projects, current, connected, showAll, onShowAll, onSelect, onNew, settingsOpen, onSettings, themePref, onThemePref, badges,
}: Props) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <svg viewBox="0 0 32 32" width="26" height="26" aria-hidden className="brand-mark">
          <rect width="32" height="32" rx="8" fill="var(--raise)" />
          <path d="M6 19h4l3-8 4 12 3-7h6" stroke="var(--wait)" strokeWidth="2.4" fill="none" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <div className="brand-text">
          <div className="brand-name">better-code</div>
          <div className={cx("conn", connected && "on")}>{connected ? "Live" : "Reconnecting"}</div>
        </div>
      </div>

      <nav className="projects" aria-label="Projects">
        <h2 className="side-title">Projects</h2>
        {projects.length === 0 && <p className="side-empty">Nothing running right now.</p>}
        <ul className="project-list">
          {projects.map((p) => {
            const running = p.agents.filter((a) => a.running).length;
            const waiting = p.agents.some((a) => agentState(a) === "waiting");
            const badge = badges?.[p.root];
            const state = waiting ? "waiting" : running ? "working" : "quiet";
            const isCurrent = p.root === current;
            return (
              <li key={p.root}>
                <Tooltip side="right" content={<><strong>{p.name}</strong><br /><span className="mono">{p.root}</span></>}>
                  <button
                    className={cx("project", isCurrent && "current")}
                    onClick={() => onSelect(p.root)}
                    aria-current={isCurrent ? "true" : undefined}
                  >
                    <span className={`pdot ${state}`} aria-hidden />
                    <span className="pinit" aria-hidden>{initials(p.name)}</span>
                    <span className="pname">{p.name}</span>
                    {running > 0 && <span className="pcount" title={`${running} running`}>{running}</span>}
                    {badge && badge.count > 0 && <span className="pbadge" title={badge.title}>{badge.count}</span>}
                    <span className="sr-only">{running ? `, ${running} running` : ""}{waiting ? ", waiting for you" : ""}</span>
                  </button>
                </Tooltip>
              </li>
            );
          })}
        </ul>
      </nav>

      <div className="side-foot">
        <div className="side-full">
          <Switch checked={showAll} onCheckedChange={onShowAll} label="Show finished" />
        </div>
        <Tooltip side="right" content={showAll ? "Hide finished work" : "Show finished work"}>
          <IconButton className="side-icon" label={showAll ? "Hide finished work" : "Show finished work"} active={showAll}
            icon={showAll ? <Eye size={16} aria-hidden /> : <EyeOff size={16} aria-hidden />}
            onClick={() => onShowAll(!showAll)} />
        </Tooltip>

        <Button className="side-new" block icon={<Plus size={15} aria-hidden />} onClick={onNew}>New session</Button>
        <Tooltip side="right" content="New session">
          <IconButton className="side-new-icon" label="New session" icon={<Plus size={16} aria-hidden />} onClick={onNew} />
        </Tooltip>

        <Tooltip side="right" content="Settings">
          <button className={cx("side-nav", settingsOpen && "on")} onClick={onSettings} aria-current={settingsOpen ? "page" : undefined}>
            <SettingsIcon size={16} aria-hidden />
            <span className="side-nav-label">Settings</span>
          </button>
        </Tooltip>

        <div className="theme-group" role="group" aria-label="Theme">
          {THEMES.map((t) => (
            <Tooltip key={t.value} content={t.label}>
              <IconButton label={t.label} icon={t.icon} size="sm" active={themePref === t.value} onClick={() => onThemePref(t.value)} />
            </Tooltip>
          ))}
        </div>
      </div>
    </aside>
  );
}
