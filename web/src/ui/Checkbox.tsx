import { useId, type ReactNode } from "react";
import { Checkbox as RC } from "radix-ui";
import { Check, Minus } from "lucide-react";
import { cx } from "./cx";

export interface CheckboxProps {
  checked: boolean | "indeterminate";
  onCheckedChange: (checked: boolean) => void;
  /** Text next to the box; clicking it toggles. Without it, give aria-label. */
  label?: ReactNode;
  description?: ReactNode;
  disabled?: boolean;
  id?: string;
  name?: string;
  "aria-label"?: string;
  className?: string;
}

export function Checkbox({ checked, onCheckedChange, label, description, disabled, id, name, className, ...aria }: CheckboxProps) {
  const auto = useId();
  const cid = id ?? auto;
  const box = (
    <RC.Root
      id={cid}
      name={name}
      checked={checked}
      disabled={disabled}
      onCheckedChange={(c) => onCheckedChange(c === true)}
      aria-label={label ? undefined : aria["aria-label"]}
      className="ui-checkbox"
    >
      <RC.Indicator className="ui-checkbox-mark">
        {checked === "indeterminate" ? <Minus size={11} strokeWidth={3} aria-hidden /> : <Check size={11} strokeWidth={3} aria-hidden />}
      </RC.Indicator>
    </RC.Root>
  );
  if (label === undefined && description === undefined) return box;
  return (
    <div className={cx("ui-check", disabled && "is-disabled", className)}>
      {box}
      <div className="ui-check-text">
        {label !== undefined && <label htmlFor={cid} className="ui-check-label">{label}</label>}
        {description !== undefined && <span className="ui-check-desc">{description}</span>}
      </div>
    </div>
  );
}
