import { useId, type ReactNode } from "react";
import { RadioGroup as RG } from "radix-ui";
import { cx } from "./cx";

export interface RadioOption<T extends string = string> {
  value: T;
  label: ReactNode;
  /** Shown under the label; every option explains itself. */
  help?: ReactNode;
  disabled?: boolean;
}

export interface RadioGroupProps<T extends string = string> {
  value: T;
  onChange: (value: T) => void;
  options: RadioOption<T>[];
  /** "list" stacks cards; "grid" packs them in columns. */
  layout?: "list" | "grid";
  name?: string;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  className?: string;
  /** Extra content under an option's card (for example a note field). Rendered outside the label. */
  note?: (o: RadioOption<T>) => ReactNode;
}

// RadioGroup renders each option as a card (the .choice family). Arrow keys
// move between options, as the native group does.
export function RadioGroup<T extends string = string>({
  value, onChange, options, layout = "list", name, className, note, ...aria
}: RadioGroupProps<T>) {
  const base = useId();
  return (
    <RG.Root
      className={cx("choices", layout === "grid" && "row", className)}
      value={value}
      onValueChange={(v) => onChange(v as T)}
      name={name}
      aria-label={aria["aria-label"]}
      aria-labelledby={aria["aria-labelledby"]}
    >
      {options.map((o) => {
        const card = (
          <label key={o.value} className={cx("choice", value === o.value && "on", o.disabled && "is-disabled")}>
            <RG.Item value={o.value} disabled={o.disabled} id={`${base}-${o.value}`} className="ui-radio">
              <RG.Indicator className="ui-radio-dot" />
            </RG.Item>
            <span>
              <strong>{o.label}</strong>
              {o.help && <span className="muted small">{o.help}</span>}
            </span>
          </label>
        );
        const extra = note?.(o);
        if (!extra) return card;
        return <div key={o.value} className="choice-row">{card}{extra}</div>;
      })}
    </RG.Root>
  );
}

// Choice is the name the settings screens use; same component.
export const Choice = RadioGroup;
