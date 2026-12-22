import { useEffect, useRef, useState, type KeyboardEvent as RKeyboardEvent, type PointerEvent as RPointerEvent, type ReactNode, type UIEvent } from "react";
import { Expand, Frame, IconButton, Shrink, ZoomIn, ZoomOut, cx } from "../ui";

// Canvas is a GitHub Actions style graph viewport. The viewport is sized by
// the content (up to min(60vh, 560px)); a slim strip under it holds the
// controls, so no node is ever under them. Auto fit keeps the content at or
// above CANVAS_MIN_FIT and never enlarges it; when even the floor does not
// fit, the focus card (the running, waiting or failed stage) is brought into
// view, else the first column. Edges fade where more content lies beyond.
// Drag the background to pan, ctrl/⌘ + wheel to zoom; a plain wheel scrolls the page.

export const CANVAS_PAD = 24;
export const CANVAS_MIN_FIT = 0.85; // auto fit never goes below this
const MAX_FIT = 1; // auto fit never enlarges the graph
const MIN_ZOOM = 0.3; // manual zoom out may go lower
const MAX_ZOOM = 2;
const BAR_H = 32; // the toolbar strip under the viewport

export type Rect = { x: number; y: number; w: number; h: number };
type View = { x: number; y: number; k: number };

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

// fitScale is the largest scale (capped at MAX_FIT, floored at CANVAS_MIN_FIT)
// at which w×h plus padding fits a vw×vh viewport.
export function fitScale(vw: number, vh: number, w: number, h: number): number {
  if (!vw || !vh) return MAX_FIT;
  const k = Math.min(MAX_FIT, (vw - 2 * CANVAS_PAD) / Math.max(1, w), (vh - 2 * CANVAS_PAD) / Math.max(1, h));
  return clamp(k, CANVAS_MIN_FIT, MAX_FIT);
}

// canvasHeight is the viewport height for content h at width vw: the content
// at its fit scale, never taller than maxH.
export function canvasHeight(vw: number, w: number, h: number, maxH: number): number {
  const k = fitScale(vw, maxH, w, h);
  return Math.round(Math.min(maxH, h * k + 2 * CANVAS_PAD));
}

// autoView places the content at its fit scale: centred when it fits. When
// the floor does not fit, focus (content coordinates) is kept in view,
// starting near its left edge; without focus the view starts at the first column.
export function autoView(vw: number, vh: number, w: number, h: number, focus?: Rect | null): View {
  const k = fitScale(vw, vh, w, h);
  const fitsX = (w + 2 * CANVAS_PAD) * k <= vw;
  const fitsY = (h + 2 * CANVAS_PAD) * k <= vh;
  // left and top are where the graph's own origin sits in the viewport.
  const edge = 12;
  let left = edge, top = edge;
  if (fitsX) left = (vw - w * k) / 2;
  else if (focus) left = clamp(16 - focus.x * k, vw - w * k - edge, edge);
  if (fitsY) top = (vh - h * k) / 2;
  else if (focus) top = clamp(16 - focus.y * k, vh - h * k - edge, edge);
  return { k, x: left - CANVAS_PAD * k, y: top - CANVAS_PAD * k };
}

// revealView moves v the least needed to keep r (content coordinates) in view.
export function revealView(v: View, r: Rect, vw: number, vh: number): View {
  const m = 16;
  const left = v.x + (CANVAS_PAD + r.x) * v.k, top = v.y + (CANVAS_PAD + r.y) * v.k;
  const w = r.w * v.k, h = r.h * v.k;
  let dx = 0, dy = 0;
  if (w + 2 * m > vw || left < m) dx = m - left;
  else if (left + w > vw - m) dx = vw - m - (left + w);
  if (h + 2 * m > vh || top < m) dy = m - top;
  else if (top + h > vh - m) dy = vh - m - (top + h);
  return dx || dy ? { ...v, x: v.x + dx, y: v.y + dy } : v;
}

const NO_PAN = "button, a, input, textarea, select, .node, .canvas-bar, [data-nopan]";

export function Canvas({ width, height, reveal, focus, label, onBackgroundClick, children }: {
  // width and height are the content size, without the padding.
  width: number; height: number; label: string;
  // reveal: a box (content coordinates) brought into view by hand (the open card).
  // focus: the card auto fit keeps visible when the graph does not fit at the floor.
  reveal?: Rect | null; focus?: Rect | null; onBackgroundClick?: () => void; children: ReactNode;
}) {
  const wrap = useRef<HTMLDivElement>(null);
  const view = useRef<HTMLDivElement>(null);
  const [cw, setCw] = useState(0);
  const [vh, setVh] = useState(() => window.innerHeight);
  const [full, setFull] = useState(false);
  const [manual, setManual] = useState<View | null>(null);
  const [panning, setPanning] = useState(false);
  // Moves made by a control (zoom, fit, reveal) glide; dragging, the wheel and
  // width changes follow their source directly.
  const [glide, setGlide] = useState(false);
  const glideTimer = useRef(0);
  const glideTo = (next: View | null) => {
    setGlide(true);
    window.clearTimeout(glideTimer.current);
    glideTimer.current = window.setTimeout(() => setGlide(false), 320);
    setManual(next);
  };
  useEffect(() => () => window.clearTimeout(glideTimer.current), []);

  useEffect(() => {
    const el = view.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setCw(el.clientWidth));
    ro.observe(el);
    const onResize = () => setVh(window.innerHeight);
    window.addEventListener("resize", onResize);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", onResize);
    };
  }, []);

  const maxH = Math.min(560, Math.round(vh * 0.6));
  const viewH = full ? vh - BAR_H : cw ? canvasHeight(cw, width, height, maxH) : Math.min(maxH, height + 2 * CANVAS_PAD);
  const auto = autoView(cw, viewH, width, height, focus);
  const v = manual ?? auto;
  const viewRef = useRef(v);
  viewRef.current = v;

  // A new reveal target (the open card) is brought into view.
  const rk = reveal ? `${reveal.x},${reveal.y},${reveal.w},${reveal.h}` : "";
  const revealRef = useRef(reveal);
  revealRef.current = reveal;
  const lastRk = useRef("");
  useEffect(() => {
    const r = revealRef.current;
    const fresh = rk !== lastRk.current;
    lastRk.current = rk;
    if (!r || !cw) return;
    const next = revealView(viewRef.current, r, cw, viewH);
    if (next !== viewRef.current) (fresh ? glideTo : setManual)(next);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rk, cw, viewH]);

  // Keep the centre when the width changes while the user has panned.
  const lastW = useRef(cw);
  useEffect(() => {
    const d = cw - lastW.current;
    lastW.current = cw;
    if (d && manual) setManual({ ...manual, x: manual.x + d / 2 });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cw]);

  // Ctrl/⌘ + wheel zooms around the pointer; everything else scrolls the page.
  useEffect(() => {
    const el = view.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (!(e.ctrlKey || e.metaKey)) return;
      e.preventDefault();
      const r = el.getBoundingClientRect();
      const cx = e.clientX - r.left, cy = e.clientY - r.top;
      const cur = viewRef.current;
      const k = clamp(cur.k * Math.exp(-e.deltaY * 0.0015), MIN_ZOOM, MAX_ZOOM);
      const next = { k, x: cx - ((cx - cur.x) * k) / cur.k, y: cy - ((cy - cur.y) * k) / cur.k };
      viewRef.current = next;
      setManual(next);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  // Esc leaves full screen and nothing else: the capture listener stops it
  // before the plan's own Esc handler and before the drawer sees it.
  useEffect(() => {
    if (!full) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopImmediatePropagation();
      e.preventDefault();
      setFull(false);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [full]);

  const onPointerDown = (e: RPointerEvent<HTMLDivElement>) => {
    // A menu opened from a card is outside the viewport, but its events still
    // bubble here through React: capturing the pointer would swallow its click.
    if (!e.currentTarget.contains(e.target as Node)) return;
    if (e.button !== 0 || (e.target as HTMLElement).closest(NO_PAN)) return;
    window.getSelection()?.removeAllRanges();
    const el = e.currentTarget;
    const sx = e.clientX, sy = e.clientY, v0 = viewRef.current;
    let far = false;
    el.setPointerCapture(e.pointerId);
    setPanning(true);
    const move = (ev: PointerEvent) => {
      if (Math.hypot(ev.clientX - sx, ev.clientY - sy) > 3) far = true;
      if (!far) return;
      const next = { ...v0, x: v0.x + ev.clientX - sx, y: v0.y + ev.clientY - sy };
      viewRef.current = next;
      setManual(next);
    };
    const up = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      el.removeEventListener("pointercancel", up);
      setPanning(false);
      if (!far) onBackgroundClick?.();
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
  };

  const zoomBy = (f: number) => {
    const el = view.current;
    if (!el) return;
    const cx = el.clientWidth / 2, cy = el.clientHeight / 2, cur = viewRef.current;
    const k = clamp(cur.k * f, MIN_ZOOM, MAX_ZOOM);
    const next = { k, x: cx - ((cx - cur.x) * k) / cur.k, y: cy - ((cy - cur.y) * k) / cur.k };
    viewRef.current = next;
    glideTo(next);
  };

  const onKey = (e: RKeyboardEvent<HTMLDivElement>) => {
    if (!e.currentTarget.contains(e.target as Node)) return;
    const step = 40;
    const pan = (dx: number, dy: number) => {
      const next = { ...viewRef.current, x: viewRef.current.x + dx, y: viewRef.current.y + dy };
      viewRef.current = next;
      glideTo(next);
    };
    switch (e.key) {
      case "ArrowLeft": pan(step, 0); break;
      case "ArrowRight": pan(-step, 0); break;
      case "ArrowUp": pan(0, step); break;
      case "ArrowDown": pan(0, -step); break;
      case "+": case "=": zoomBy(1.2); break;
      case "-": zoomBy(1 / 1.2); break;
      case "0": glideTo(null); break;
      default: return;
    }
    e.preventDefault();
  };

  // Focusing a card out of view makes the browser scroll the clipped viewport:
  // turn that into a pan, or the edge fades and the drag would be off.
  const onScroll = (e: UIEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    const dx = el.scrollLeft, dy = el.scrollTop;
    if (!dx && !dy) return;
    el.scrollLeft = 0;
    el.scrollTop = 0;
    const next = { ...viewRef.current, x: viewRef.current.x - dx, y: viewRef.current.y - dy };
    viewRef.current = next;
    setManual(next);
  };

  // Edges of the content that lie beyond the viewport fade out.
  const left = v.x + CANVAS_PAD * v.k, right = v.x + (CANVAS_PAD + width) * v.k;
  const top = v.y + CANVAS_PAD * v.k, bottom = v.y + (CANVAS_PAD + height) * v.k;
  const fadeL = left < -1, fadeR = right > cw + 1, fadeT = top < -1, fadeB = bottom > viewH + 1;
  const pct = Math.round(v.k * 100);
  return (
    <div ref={wrap} role="region" aria-label={label}
      className={cx("canvas", panning && "panning", glide && !panning && "glide", full && "canvas-full")}>
      <div ref={view} tabIndex={0} aria-label="Graph viewport: drag or use arrow keys to pan, plus and minus to zoom"
        className="canvas-view" style={full ? undefined : { height: viewH }}
        onPointerDown={onPointerDown} onKeyDown={onKey} onScroll={onScroll}>
        <div className="canvas-inner" style={{ transform: `translate(${v.x}px, ${v.y}px) scale(${v.k})` }}>
          <div className="graph" style={{ width, height, left: CANVAS_PAD, top: CANVAS_PAD }}>
            {children}
          </div>
        </div>
        {fadeL && <span className="canvas-fade l" aria-hidden />}
        {fadeR && <span className="canvas-fade r" aria-hidden />}
        {fadeT && <span className="canvas-fade t" aria-hidden />}
        {fadeB && <span className="canvas-fade b" aria-hidden />}
      </div>
      <div className="canvas-bar" role="toolbar" aria-label="Graph view">
        <span className="canvas-hint">Drag to pan · Ctrl/⌘ + wheel to zoom</span>
        <span className="canvas-spacer" />
        <IconButton size="sm" label="Zoom out" icon={<ZoomOut size={14} aria-hidden />} onClick={() => zoomBy(1 / 1.2)} />
        <span className="canvas-zoom mono" aria-live="polite">{pct}%</span>
        <IconButton size="sm" label="Zoom in" icon={<ZoomIn size={14} aria-hidden />} onClick={() => zoomBy(1.2)} />
        <IconButton size="sm" label="Fit to view" active={!manual} icon={<Frame size={14} aria-hidden />} onClick={() => glideTo(null)} />
        <IconButton size="sm" label={full ? "Exit full screen (Esc)" : "Full screen"} active={full}
          icon={full ? <Shrink size={14} aria-hidden /> : <Expand size={14} aria-hidden />} onClick={() => setFull(!full)} />
      </div>
    </div>
  );
}
