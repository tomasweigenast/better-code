import type { ReactNode } from "react";

export interface SectionProps {
  title: ReactNode;
  help?: ReactNode;
  children?: ReactNode;
}

// Section is one titled group of options with an explanation.
export function Section({ title, help, children }: SectionProps) {
  return (
    <section className="set-section">
      <header>
        <h3>{title}</h3>
        {help !== undefined && <p className="muted">{help}</p>}
      </header>
      {children}
    </section>
  );
}
