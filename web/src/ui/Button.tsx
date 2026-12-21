import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from "react";
import { cx } from "./cx";

export type ButtonVariant = "default" | "primary" | "ok" | "danger" | "ghost" | "danger-ghost";
export type ButtonSize = "sm" | "md";

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  /** Stretches to the container width. */
  block?: boolean;
  /** Leading icon, e.g. a lucide icon. */
  icon?: ReactNode;
  /** Shows the busy state and disables the button. */
  busy?: boolean;
}

const VARIANT_CLASS: Record<ButtonVariant, string> = {
  default: "",
  primary: "primary",
  ok: "ok",
  danger: "danger",
  ghost: "ghost",
  "danger-ghost": "danger-ghost",
};

// Button is the one text button. The classes are the existing .btn family, so
// screens that still write them by hand look the same.
export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = "default", size = "md", block, icon, busy, className, children, disabled, type = "button", ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      type={type}
      className={cx("btn", VARIANT_CLASS[variant], size === "sm" && "sm", block && "wide", busy && "busy", className)}
      disabled={disabled || busy}
      aria-busy={busy || undefined}
      {...rest}
    >
      {icon}
      {children}
    </button>
  );
});
