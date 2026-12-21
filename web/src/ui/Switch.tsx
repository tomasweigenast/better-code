import { useId, type ReactNode } from "react";
import { Switch as RSw } from "radix-ui";
import { cx } from "./cx";

export interface SwitchProps {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  label?: ReactNode;
  description?: ReactNode;
  disabled?: boolean;
  id?: string;
  name?: string;
  "aria-label"?: string;
  className?: string;
}

export function Switch({ checked, onCheckedChange, label, description, disabled, id, name, className, ...aria }: SwitchProps) {
  const auto = useId();
  const sid = id ?? auto;
  const sw = (
    <RSw.Root
      id={sid}
      name={name}
      checked={checked}
      disabled={disabled}
      onCheckedChange={onCheckedChange}
      aria-label={label ? undefined : aria["aria-label"]}
      className="ui-switch"
    >
      <RSw.Thumb className="ui-switch-thumb" />
    </RSw.Root>
  );
  if (label === undefined && description === undefined) return sw;
  return (
    <div className={cx("ui-check", disabled && "is-disabled", className)}>
      {sw}
      <div className="ui-check-text">
        {label !== undefined && <label htmlFor={sid} className="ui-check-label">{label}</label>}
        {description !== undefined && <span className="ui-check-desc">{description}</span>}
      </div>
    </div>
  );
}
