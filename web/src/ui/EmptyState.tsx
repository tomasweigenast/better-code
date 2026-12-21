import type { ReactNode } from "react";
import { cx } from "./cx";

export interface EmptyStateProps {
  icon?: ReactNode;
  title: ReactNode;
  description?: ReactNode;
  /** Buttons under the text. */
  actions?: ReactNode;
  /** Fits inside a panel instead of filling the page. */
  compact?: boolean;
  /** role=alert for errors that need attention. */
  tone?: "neutral" | "error";
}

export function EmptyState({ icon, title, description, actions, compact, tone = "neutral" }: EmptyStateProps) {
  return (
    <div className={cx("ui-empty", compact && "compact", tone === "error" && "error")} role={tone === "error" ? "alert" : undefined}>
      {icon && <div className="ui-empty-icon" aria-hidden>{icon}</div>}
      <h2 className="ui-empty-title">{title}</h2>
      {description && <p className="ui-empty-desc">{description}</p>}
      {actions && <div className="ui-empty-actions">{actions}</div>}
    </div>
  );
}
