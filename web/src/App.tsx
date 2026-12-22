import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent as RKeyboardEvent, type PointerEvent as RPointerEvent } from "react";
import { useLive } from "./live";
import { useTheme } from "./theme";
import { Sidebar, type SideBadge } from "./components/Sidebar";
import { ProjectView } from "./components/ProjectView";
import { Console } from "./components/Console";
import { NewSession } from "./components/NewSession";
import { Settings, SETTINGS_TABS, type SettingsTab } from "./components/Settings";
import type { Agent, Project } from "./types";
import { drawerSlot, useDrawerSlot } from "./drawerSlot";

function readHash(): { project: string | null; agent: string | null; settings: SettingsTab | null } {
  const q = new URLSearchParams(window.location.hash.slice(1));
  const t = q.get("settings");
  const settings = t === null ? null : (SETTINGS_TABS as readonly string[]).includes(t) ? (t as SettingsTab) : "general";
  return { project: q.get("project"), agent: q.get("agent"), settings };
}

// The console drawer is resizable. Its width is kept per browser and clamped
// again whenever the window changes size. Below MAIN_MIN left for the page,
// the drawer covers the page instead of squeezing it.
const DRAWER_KEY = "bc.drawer.w";
const RAIL = 56; // the sidebar as an icon rail while the drawer is open
const DRAWER_MIN = 420;
const DRAWER_MAX = 720;
const MAIN_MIN = 560;
const STEP = 16; // keyboard resize step

const drawerMax = (vw: number) => Math.max(DRAWER_MIN, Math.min(DRAWER_MAX, vw - RAIL));
export const clampDrawer = (w: number, vw: number) => Math.round(Math.min(drawerMax(vw), Math.max(DRAWER_MIN, w)));

function useDrawerWidth() {
  const [stored, setStored] = useState<number | null>(() => {
    const v = Number(localStorage.getItem(DRAWER_KEY));
    return v > 0 ? v : null;
  });
  const [vw, setVw] = useState(() => window.innerWidth);
  useEffect(() => {
    const on = () => setVw(window.innerWidth);
    window.addEventListener("resize", on);
    return () => window.removeEventListener("resize", on);
  }, []);
  // Default: clamp(420px, 38%, 720px) of the window.
  const width = clampDrawer(stored ?? vw * 0.38, vw);
  const setWidth = (w: number) => {
    const c = clampDrawer(w, vw);
    setStored(c);
    localStorage.setItem(DRAWER_KEY, String(c));
  };
  return { width, vw, max: drawerMax(vw), setWidth };
}

function DrawerResizer({ width, vw, max, onWidth }: { width: number; vw: number; max: number; onWidth: (w: number) => void }) {
  const onPointerDown = (e: RPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = e.currentTarget;
    el.setPointerCapture(e.pointerId);
    document.documentElement.classList.add("resizing"); // follow the pointer, no easing
    const move = (ev: PointerEvent) => onWidth(vw - ev.clientX);
    const up = () => {
      document.documentElement.classList.remove("resizing");
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      el.removeEventListener("pointercancel", up);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
  };
  const onKeyDown = (e: RKeyboardEvent<HTMLDivElement>) => {
    const next = {
      ArrowLeft: width + STEP, ArrowRight: width - STEP, Home: DRAWER_MIN, End: max,
    }[e.key as "ArrowLeft"];
    if (next === undefined) return;
    e.preventDefault();
    onWidth(next);
  };
  return (
    <div className="drawer-resize" role="separator" aria-orientation="vertical" aria-label="Resize the agent panel" tabIndex={0}
      aria-valuemin={DRAWER_MIN} aria-valuemax={max} aria-valuenow={width} aria-valuetext={`${width} pixels`}
      onPointerDown={onPointerDown} onKeyDown={onKeyDown} />
  );
}

export function App() {
  const live = useLive();
  const th = useTheme();
  const [showAll, setShowAll] = useState(() => localStorage.getItem("bc.showAll") === "1");
  const [sel, setSel] = useState(readHash);
  const [creating, setCreating] = useState(false);
  const drawer = useDrawerWidth();
  const slot = useDrawerSlot();
  const mainRef = useRef<HTMLElement>(null);
  const hostRef = useCallback((el: HTMLDivElement | null) => drawerSlot.setHost(el), []);
  const planOpen = slot.owner !== null;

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

  // Projects with memory proposals waiting are listed even without agents, so
  // a proposal cannot be forgotten. Their page works from the memory alone.
  const projects = useMemo(() => {
    const all: Project[] = [...(live.snap?.projects ?? [])];
    const pending = live.snap?.memory_pending ?? {};
    for (const root of Object.keys(pending)) {
      if (pending[root] > 0 && !all.some((p) => p.root === root)) {
        all.push({ root, name: root.split("/").filter(Boolean).pop() ?? root, active: false, agents: [], plans: [], questions: [] });
      }
    }
    return showAll ? all : all.filter((p) => p.active || p.root === sel.project || (pending[p.root] ?? 0) > 0);
  }, [live.snap, showAll, sel.project]);

  // Pending memory proposals per project, shown as a count in the sidebar.
  const memoryBadges = useMemo(() => {
    const out: Record<string, SideBadge> = {};
    for (const [root, n] of Object.entries(live.snap?.memory_pending ?? {})) {
      if (n > 0) out[root] = { count: n, title: `${n} memory ${n === 1 ? "proposal" : "proposals"} to review` };
    }
    return out;
  }, [live.snap]);

  const project = projects.find((p) => p.root === sel.project) ?? projects[0] ?? null;
  const agent: Agent | null = sel.settings ? null : project?.agents.find((a) => a.id === sel.agent) ?? null;

  // The drawer covers the page when less than MAIN_MIN is left beside it.
  const overlay = drawer.vw - RAIL - drawer.width < MAIN_MIN;
  const open = (!!agent && !!project) || planOpen;
  const shell = open ? `with-console rail ${overlay ? "overlay" : ""}` : "";
  // Esc closes the drawer (the canvas's full screen takes the first Esc, see
  // Canvas.tsx). Inside a field or the terminal Esc belongs to them.
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      if ((e.target as HTMLElement).closest("input, textarea, select, [contenteditable], .xterm")) return;
      if (planOpen) drawerSlot.setOwner(null);
      else if (agent && project) go(project.root, null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, planOpen, agent, project]);
  // A new page (project or settings tab) fades in. The Web Animations API
  // keeps the page mounted: a key would reset its state.
  const page = sel.settings ? `settings:${sel.settings}` : project?.root ?? "";
  useEffect(() => {
    if (!page || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const el = sel.settings ? mainRef.current?.querySelector(".settings-main") : mainRef.current?.firstElementChild;
    el?.animate?.([{ opacity: 0, transform: "translateY(8px)" }, { opacity: 1, transform: "none" }], { duration: 260, easing: "cubic-bezier(.16, 1, .3, 1)" });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [page]);
  return (
    <div className={`app ${shell}`} style={{ "--drawer-w": `${drawer.width}px` } as CSSProperties}>
      <Sidebar
        projects={projects}
        badges={memoryBadges}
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
      <main className="main" ref={mainRef}>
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
            connected={live.connected}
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
      {open && (
        <aside className="drawer" aria-label={planOpen ? "Plan panel" : "Agent panel"}>
          <DrawerResizer width={drawer.width} vw={drawer.vw} max={drawer.max} onWidth={drawer.setWidth} />
          {planOpen
            ? <div ref={hostRef} className="drawer-panel" />
            : <Console key={agent!.id} agent={agent!} theme={th.theme} onClose={() => go(project!.root, null)} onChanged={live.refresh} />}
        </aside>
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
