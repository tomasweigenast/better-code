import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from "react";
import { cx } from "./cx";

export interface IconButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "children"> {
  /** Accessible name; also the native tooltip. Required: icons have no text. */
  label: string;
  icon: ReactNode;
  size?: "sm" | "md";
  /** Pressed state for toggles. */
  active?: boolean;
  /** Red on hover, for destructive icons. */
  danger?: boolean;
}

export const IconButton = forwardRef<HTMLButtonElement, IconButtonProps>(function IconButton(
  { label, icon, size = "md", active, danger, className, type = "button", ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      type={type}
      title={label}
      aria-label={label}
      aria-pressed={active === undefined ? undefined : active}
      className={cx("ui-icon-btn", size === "sm" && "sm", active && "on", danger && "danger", className)}
      {...rest}
    >
      {icon}
    </button>
  );
});
