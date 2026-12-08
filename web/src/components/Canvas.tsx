import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type MouseEvent as RMouseEvent, type MutableRefObject, type PointerEvent as RPointerEvent } from "react";

export type Pt = { x: number; y: number };

const PAD = 32; // inset around the graph so cards and outlines never clip
const MIN_K = 0.4;
const MAX_K = 2;
const MAX_H = 640;

type View = { x: number; y: number; k: number; h?: number };

function load<T>(key: string): T | null {
  try {
    const s = localStorage.getItem(key);
    return s ? (JSON.parse(s) as T) : null;
  } catch {
    return null;
  }
}

function save(key: string, v: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {
    // storage full or disabled: layout just won't persist
  }
}

const clampK = (k: number) => Math.min(MAX_K, Math.max(MIN_K, k));

const NONE: ReadonlySet<string> = new Set();

// useNodeDrag overlays user-moved positions (persisted under key) on the
// computed layout. Pass `zoom` to the Canvas so drags follow the scale.
// It also keeps the picked cards (shift/⌘ click, or a marquee through
// `pick`): dragging one of them moves them all.
export function useNodeDrag(key: string, base: Record<string, Pt>) {
  const [over, setOver] = useState<Record<string, Pt>>(() => load(key) ?? {});
  const [dragging, setDragging] = useState<ReadonlySet<string>>(NONE);
  const [picked, setPicked] = useState<ReadonlySet<string>>(NONE);
  const zoom = useRef(1);
  const moved = useRef(false);
  const pos: Record<string, Pt> = {};
  for (const id of Object.keys(base)) pos[id] = over[id] ?? base[id];

  const clearPicked = useCallback(() => setPicked(NONE), []);
  const pick = (ids: string[], additive = false) => setPicked(new Set(additive ? [...picked, ...ids] : ids));
  // Esc drops the selection.
  const any = picked.size > 0;
  useEffect(() => {
    if (!any) return;
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") setPicked(NONE); };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [any]);

  const start = (e: RPointerEvent, id: string) => {
    if (e.button !== 0) return;
    e.stopPropagation(); // don't pan the canvas
    window.getSelection()?.removeAllRanges();
    if (e.shiftKey || e.metaKey || e.ctrlKey) {
      const next = new Set(picked);
      if (!next.delete(id)) next.add(id);
      setPicked(next);
      moved.current = true; // the click that follows must not open the card
      return;
    }
    const ids = picked.has(id) ? [...picked].filter((i) => pos[i]) : [id];
    if (!picked.has(id) && picked.size) setPicked(NONE);
    const group = new Set(ids);
    const sx = e.clientX, sy = e.clientY;
    const p0 = Object.fromEntries(ids.map((i) => [i, pos[i]]));
    // The group stops as one at the top and left edges, keeping its shape.
    const minX = Math.min(...ids.map((i) => p0[i].x)), minY = Math.min(...ids.map((i) => p0[i].y));
    moved.current = false;
    let last = over;
    let raf = 0;
    const move = (ev: PointerEvent) => {
      let dx = (ev.clientX - sx) / zoom.current, dy = (ev.clientY - sy) / zoom.current;
      if (!moved.current && Math.hypot(dx, dy) < 4) return;
      moved.current = true;
      dx = Math.round(Math.max(dx, -minX));
      dy = Math.round(Math.max(dy, -minY));
      last = { ...last };
      for (const i of ids) last[i] = { x: p0[i].x + dx, y: p0[i].y + dy };
      if (!raf) raf = requestAnimationFrame(() => { raf = 0; setDragging(group); setOver(last); });
    };
    const up = () => {
      if (raf) { cancelAnimationFrame(raf); raf = 0; }
      if (moved.current) setOver(last);
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      setDragging(NONE);
      if (moved.current) save(key, last);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  // Swallow the click that ends a drag so it doesn't select the card.
  const clickGuard = (e: RMouseEvent) => {
    if (moved.current) {
      e.stopPropagation();
      e.preventDefault();
      moved.current = false;
    }
  };

  const reset = () => {
    setOver({});
    try { localStorage.removeItem(key); } catch { /* ignore */ }
  };

  return { pos, start, clickGuard, dragging, picked, pick, clearPicked, reset, zoom, customized: Object.keys(over).length > 0 };
}

// bbox returns the content size for positioned boxes.
export function bbox(pos: Record<string, Pt>, w: number, h: number) {
  const ps = Object.values(pos);
  return {
    width: Math.max(w, ...ps.map((p) => p.x + w)),
    height: Math.max(h, ...ps.map((p) => p.y + h)),
  };
}

// Canvas is a pannable, zoomable, vertically resizable viewport with a dot grid.
// Drag the background (or scroll) to move, ctrl/⌘ + wheel to zoom.
export type Rect = { x: number; y: number; w: number; h: number };

export function Canvas({ width, height, storageKey, zoom, onResetLayout, customized, reveal, onMarquee, onBackgroundClick, children }: {
  width: number; height: number; storageKey: string; zoom?: MutableRefObject<number>;
  onResetLayout?: () => void; customized?: boolean;
  // onMarquee gets the box (graph coordinates) drawn with shift + drag;
  // additive when ⌘/ctrl was held too.
  onMarquee?: (r: Rect, additive: boolean) => void; onBackgroundClick?: () => void;
  // reveal is a box in graph coordinates kept in view (the selected card).
  reveal?: Rect | null; children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const fullH = height + PAD * 2;
  const [view, setView] = useState<View>(() => load<View>(storageKey) ?? { x: 0, y: 0, k: 1 });
  const viewRef = useRef(view);
  if (zoom) zoom.current = view.k;

  // Pointer and wheel events fire faster than frames: render at most once
  // per frame and persist once the motion settles.
  const raf = useRef(0);
  const saveT = useRef(0);
  const apply = useCallback((v: View) => {
    viewRef.current = v;
    if (!raf.current) raf.current = requestAnimationFrame(() => { raf.current = 0; setView(viewRef.current); });
  }, []);
  const update = useCallback((v: View) => {
    apply(v);
    clearTimeout(saveT.current);
    saveT.current = window.setTimeout(() => save(storageKey, viewRef.current), 250);
  }, [apply, storageKey]);
  // While the view moves, CSS animations pause: repainting animated edges
  // and dots inside a transformed layer every frame is what made panning lag.
  const [moving, setMoving] = useState(false);
  const moveT = useRef(0);
  const nudge = useCallback(() => {
    setMoving(true);
    clearTimeout(moveT.current);
    moveT.current = window.setTimeout(() => setMoving(false), 200);
  }, []);
  useEffect(() => () => { cancelAnimationFrame(raf.current); clearTimeout(saveT.current); clearTimeout(moveT.current); }, []);

  // showRect pans the least needed to bring r (graph coordinates) into view.
  const revealRef = useRef(reveal);
  revealRef.current = reveal;
  const showRect = useCallback((r: Rect | null | undefined) => {
    const el = ref.current;
    if (!r || !el) return;
    const v = viewRef.current, m = 16;
    const W = el.clientWidth, H = el.clientHeight;
    const left = v.x + (PAD + r.x) * v.k, top = v.y + (PAD + r.y) * v.k;
    const w = r.w * v.k, h = r.h * v.k;
    let dx = 0, dy = 0;
    if (w + 2 * m > W || left < m) dx = m - left;
    else if (left + w > W - m) dx = W - m - (left + w);
    if (h + 2 * m > H || top < m) dy = m - top;
    else if (top + h > H - m) dy = H - m - (top + h);
    if (dx || dy) update({ ...v, x: v.x + dx, y: v.y + dy });
  }, [update]);
  const rk = reveal ? `${reveal.x},${reveal.y},${reveal.w},${reveal.h}` : "";
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => showRect(revealRef.current), [rk, showRect]);

  // Wheel needs a non-passive listener to stop the page from scrolling.
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const v = viewRef.current;
      if (e.ctrlKey || e.metaKey) {
        const r = el.getBoundingClientRect();
        const cx = e.clientX - r.left, cy = e.clientY - r.top;
        const k = clampK(v.k * Math.exp(-e.deltaY * 0.0015));
        update({ ...v, k, x: cx - ((cx - v.x) * k) / v.k, y: cy - ((cy - v.y) * k) / v.k });
      } else {
        update({ ...v, x: v.x - e.deltaX, y: v.y - e.deltaY });
      }
      nudge();
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [update, nudge]);

  // Remember the height the user resized the viewport to.
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    let first = true;
    let w0 = el.clientWidth;
    const ro = new ResizeObserver(() => {
      // When a side panel narrows the canvas, keep what was centered centered
      // and the selected card in view.
      const w = el.clientWidth;
      if (w !== w0 && w0 > 0 && w > 0) {
        apply({ ...viewRef.current, x: viewRef.current.x + (w - w0) / 2 });
        showRect(revealRef.current);
      }
      w0 = w;
      if (first) { first = false; return; }
      const h = el.offsetHeight;
      if (viewRef.current.h === undefined && h === autoH.current) return; // our own sizing
      if (h !== viewRef.current.h) update({ ...viewRef.current, h });
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [update, apply, showRect]);

  // Until the user resizes it, fill the height left below the canvas top.
  const [avail, setAvail] = useState(0);
  const autoH = useRef(0);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const calc = () => setAvail(Math.max(180, Math.round(window.innerHeight - el.getBoundingClientRect().top - 16)));
    calc();
    window.addEventListener("resize", calc);
    return () => window.removeEventListener("resize", calc);
  }, []);

  const [panning, setPanning] = useState(false);
  const [marquee, setMarquee] = useState<Rect | null>(null);
  const onPointerDown = (e: RPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || (e.target as HTMLElement).closest("button, .node, .canvas-tools, a, input, select")) return;
    window.getSelection()?.removeAllRanges();
    const sx = e.clientX, sy = e.clientY, v0 = viewRef.current;
    e.currentTarget.setPointerCapture(e.pointerId);
    const el = e.currentTarget;
    if (e.shiftKey && onMarquee) {
      // Shift + drag draws a selection box instead of panning.
      const box = el.getBoundingClientRect();
      const at = (cx: number, cy: number) => ({ x: (cx - box.left - v0.x) / v0.k - PAD, y: (cy - box.top - v0.y) / v0.k - PAD });
      const p0 = at(sx, sy);
      const additive = e.metaKey || e.ctrlKey;
      let r: Rect | null = null;
      const move = (ev: PointerEvent) => {
        const p = at(ev.clientX, ev.clientY);
        r = { x: Math.min(p0.x, p.x), y: Math.min(p0.y, p.y), w: Math.abs(p.x - p0.x), h: Math.abs(p.y - p0.y) };
        setMarquee(r);
      };
      const up = () => {
        el.removeEventListener("pointermove", move);
        el.removeEventListener("pointerup", up);
        setMarquee(null);
        if (r && (r.w > 3 || r.h > 3)) onMarquee(r, additive);
      };
      el.addEventListener("pointermove", move);
      el.addEventListener("pointerup", up);
      return;
    }
    setPanning(true);
    let far = false;
    const move = (ev: PointerEvent) => {
      if (Math.hypot(ev.clientX - sx, ev.clientY - sy) > 3) far = true;
      apply({ ...v0, x: v0.x + ev.clientX - sx, y: v0.y + ev.clientY - sy });
    };
    const up = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      setPanning(false);
      save(storageKey, viewRef.current);
      if (!far) onBackgroundClick?.();
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
  };

  const zoomBy = (f: number) => {
    const el = ref.current!;
    const cx = el.clientWidth / 2, cy = el.clientHeight / 2, v = viewRef.current;
    const k = clampK(v.k * f);
    update({ ...v, k, x: cx - ((cx - v.x) * k) / v.k, y: cy - ((cy - v.y) * k) / v.k });
  };
  const fit = () => {
    const el = ref.current!;
    const k = clampK(Math.min(1, el.clientWidth / (width + PAD * 2), el.clientHeight / fullH));
    update({ ...viewRef.current, k, x: (el.clientWidth - (width + PAD * 2) * k) / 2, y: (el.clientHeight - fullH * k) / 2 });
  };

  const g = 20 * view.k;
  autoH.current = avail || Math.min(MAX_H, Math.max(180, fullH + 8));
  return (
    <div ref={ref} className={`canvas ${panning ? "panning" : ""} ${panning || moving ? "moving" : ""}`} onPointerDown={onPointerDown}
      style={{
        height: view.h ?? autoH.current,
        backgroundSize: `${g}px ${g}px`,
        backgroundPosition: `${view.x}px ${view.y}px`,
      }}>
      <div className="canvas-inner" style={{ transform: `translate(${view.x}px, ${view.y}px) scale(${view.k})`, padding: PAD }}>
        <div className="graph" style={{ width, height }}>
          {children}
          {marquee && <div className="marquee" style={{ left: marquee.x, top: marquee.y, width: marquee.w, height: marquee.h }} />}
        </div>
      </div>
      <div className="canvas-tools">
        {onMarquee && <span className="canvas-hint" title="Shift + drag the background to select cards, shift + click to add or remove one. Drag a selected card to move them all.">Shift + drag to select</span>}
        <button className="mini icon" onClick={() => zoomBy(1 / 1.2)} title="Zoom out (ctrl/⌘ + wheel)" aria-label="Zoom out">−</button>
        <span className="canvas-zoom mono">{Math.round(view.k * 100)}%</span>
        <button className="mini icon" onClick={() => zoomBy(1.2)} title="Zoom in (ctrl/⌘ + wheel)" aria-label="Zoom in">+</button>
        <button className="mini" onClick={fit} title="Fit everything in view">Fit</button>
        {onResetLayout && customized && (
          <button className="mini" onClick={onResetLayout} title="Put the cards back where they were laid out">Reset layout</button>
        )}
      </div>
    </div>
  );
}
