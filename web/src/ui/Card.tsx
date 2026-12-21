import type { ReactNode } from "react";
import { cx } from "./cx";

export interface CardProps {
  title?: ReactNode;
  /** Right side of the title row: buttons, badges. */
  actions?: ReactNode;
  children?: ReactNode;
  /** Compact padding for dense lists. */
  dense?: boolean;
  className?: string;
}

export function Card({ title, actions, children, dense, className }: CardProps) {
  return (
    <section className={cx("ui-card", dense && "dense", className)}>
      {(title !== undefined || actions !== undefined) && (
        <header className="ui-card-head">
          {title !== undefined && <h2 className="ui-card-title">{title}</h2>}
          {actions !== undefined && <div className="ui-card-actions">{actions}</div>}
        </header>
      )}
      {children}
    </section>
  );
}
