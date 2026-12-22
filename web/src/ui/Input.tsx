import { forwardRef, type InputHTMLAttributes, type TextareaHTMLAttributes } from "react";
import { cx } from "./cx";

export interface InputProps extends InputHTMLAttributes<HTMLInputElement> {
  /** Marks the value as invalid (red border; pair with a Field error). */
  invalid?: boolean;
  /** Monospace, for ids, paths and commands. */
  mono?: boolean;
}

export const Input = forwardRef<HTMLInputElement, InputProps>(function Input(
  { invalid, mono, className, ...rest },
  ref,
) {
  return (
    <input
      ref={ref}
      className={cx("ui-input", mono && "mono", invalid && "invalid", className)}
      aria-invalid={invalid || undefined}
      {...rest}
    />
  );
});

export interface TextareaProps extends TextareaHTMLAttributes<HTMLTextAreaElement> {
  invalid?: boolean;
  mono?: boolean;
}

export const Textarea = forwardRef<HTMLTextAreaElement, TextareaProps>(function Textarea(
  { invalid, mono, className, ...rest },
  ref,
) {
  return (
    <textarea
      ref={ref}
      className={cx("ui-textarea", mono && "mono", invalid && "invalid", className)}
      aria-invalid={invalid || undefined}
      {...rest}
    />
  );
});
