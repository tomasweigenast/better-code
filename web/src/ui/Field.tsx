import type { ReactNode } from "react";
import { useId } from "react";
import { cx } from "./cx";

export interface FieldRenderProps {
  id: string;
  describedBy?: string;
  invalid: boolean;
}

export interface FieldProps {
  label: ReactNode;
  hint?: ReactNode;
  error?: ReactNode;
  /** A control, or a function that receives the id to put on it. */
  children: ReactNode | ((p: FieldRenderProps) => ReactNode);
  /** Label beside the control instead of above it. */
  inline?: boolean;
  id?: string;
  className?: string;
}

// Field wires a label, hint and error to one control. Use the render form so
// the label's htmlFor and the hint's aria-describedby point at the control.
export function Field({ label, hint, error, children, inline, id, className }: FieldProps) {
  const auto = useId();
  const fid = id ?? auto;
  const hintId = hint ? `${fid}-hint` : undefined;
  const errId = error ? `${fid}-error` : undefined;
  const describedBy = [errId, hintId].filter(Boolean).join(" ") || undefined;
  const invalid = !!error;
  return (
    <div className={cx("ui-field", inline && "inline", invalid && "invalid", className)}>
      <label htmlFor={fid} className="ui-field-label">{label}</label>
      {typeof children === "function" ? children({ id: fid, describedBy, invalid }) : children}
      {error ? <p id={errId} className="ui-field-error" role="alert">{error}</p>
        : hint ? <p id={hintId} className="ui-field-hint">{hint}</p> : null}
    </div>
  );
}
