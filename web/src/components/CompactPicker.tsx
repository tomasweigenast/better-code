import type { Compact } from "../types";
import { Field, Input, Select } from "../ui";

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
  const options = [
    ...(inherit !== undefined ? [{ value: "inherit", label: inherit }] : []),
    { value: "never", label: "Never" },
    { value: "threshold", label: "When the steps start, if context is over…" },
    { value: "always", label: "Always when the steps start" },
  ];
  return (
    <div className="compact-picker">
      <Field label="Compact context">
        {({ id }) => (
          <Select id={id} block value={inherit === undefined && mode === "inherit" ? "threshold" : mode}
            onChange={(v) => pick(v as Mode)} options={options} />
        )}
      </Field>
      {mode === "threshold" && (
        <Field label="Context used" inline>
          {({ id }) => (
            <div className="input-suffix">
              <Input id={id} type="number" min={1} max={100} step={5} value={threshold} className="w-compact"
                onChange={(e) => onChange({ after_steps: false, threshold: Math.min(100, Math.max(1, Number(e.target.value) || 1)) })} />
              <span className="muted small">% of context</span>
            </div>
          )}
        </Field>
      )}
      <p className="muted small compact-note">
        Sent when the turn ends and its review, tests or other steps start: the session is idle then and the fix
        rounds start lighter. With no steps nothing is compacted.
      </p>
    </div>
  );
}
