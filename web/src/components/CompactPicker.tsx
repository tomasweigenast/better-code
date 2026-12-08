import type { Compact } from "../types";

type Mode = "inherit" | "never" | "threshold" | "always";

const modeOf = (c: Compact | undefined | null): Mode =>
  !c ? "inherit" : c.after_steps ? "always" : c.threshold > 0 ? "threshold" : "never";

// CompactPicker sets when bc sends /compact to a session: when its turn ends
// and its steps (review, tests...) start. Without steps nothing is compacted.
// With inherit, unset (null) means the setting of the level above applies.
export function CompactPicker({ value, onChange, inherit }: {
  value: Compact | null | undefined; onChange: (c: Compact | null) => void; inherit?: string;
}) {
  const mode = modeOf(value);
  const threshold = value && value.threshold > 0 ? value.threshold : 50;
  const pick = (m: Mode) => onChange(
    m === "inherit" ? null
      : m === "always" ? { after_steps: true, threshold }
        : m === "never" ? { after_steps: false, threshold: 0 }
          : { after_steps: false, threshold });
  return (
    <div className="compact-picker">
      <label>Compact context
        <select value={inherit === undefined && mode === "inherit" ? "threshold" : mode}
          onChange={(e) => pick(e.target.value as Mode)}>
          {inherit !== undefined && <option value="inherit">{inherit}</option>}
          <option value="never">Never</option>
          <option value="threshold">When the steps start, if context is over…</option>
          <option value="always">Always when the steps start</option>
        </select>
      </label>
      {mode === "threshold" && (
        <label className="field inline">
          <input type="number" min={1} max={100} step={5} value={threshold}
            onChange={(e) => onChange({ after_steps: false, threshold: Math.min(100, Math.max(1, Number(e.target.value) || 1)) })} />
          <span>% of context used</span>
        </label>
      )}
      <p className="muted small">
        Sent when the turn ends and its review, tests or other steps start: the session is idle then and the fix
        rounds start lighter. With no steps nothing is compacted.
      </p>
    </div>
  );
}
