// Trace draws an agent's output rate over the last samples as a filled line,
// like a seismograph: flat when the agent is quiet, spiky while it writes.
export function Trace({ data, state }: { data: number[] | undefined; state: string }) {
  const w = 240;
  const h = 34;
  const pts = data ?? [];
  const max = Math.max(512, ...pts);
  const step = pts.length > 1 ? w / (pts.length - 1) : w;
  const y = (v: number) => h - 2 - (Math.log1p(v) / Math.log1p(max)) * (h - 6);
  const line = pts.map((v, i) => `${i ? "L" : "M"}${(i * step).toFixed(1)},${y(v).toFixed(1)}`).join(" ");
  return (
    <svg className={`trace s-${state}`} viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none" aria-hidden>
      <line x1="0" x2={w} y1={h - 2} y2={h - 2} className="trace-base" />
      {pts.length > 1 && (
        <>
          <path d={`${line} L${w},${h} L0,${h} Z`} className="trace-fill" />
          <path d={line} className="trace-line" />
        </>
      )}
    </svg>
  );
}
