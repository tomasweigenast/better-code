import type { ReactNode } from "react";
import { Tabs as RT } from "radix-ui";
import { cx } from "./cx";

export interface TabItem<T extends string = string> {
  value: T;
  label: ReactNode;
  count?: number;
  disabled?: boolean;
}

export interface TabsProps<T extends string = string> {
  value: T;
  onChange: (value: T) => void;
  items: TabItem<T>[];
  "aria-label": string;
  className?: string;
}

// Tabs renders only the tab list. Render the panels yourself, keyed on value.
// The .tabs class keeps the look the settings navigation already has.
export function Tabs<T extends string = string>({ value, onChange, items, className, ...aria }: TabsProps<T>) {
  return (
    <RT.Root value={value} onValueChange={(v) => onChange(v as T)}>
      <RT.List className={cx("tabs", className)} aria-label={aria["aria-label"]}>
        {items.map((t) => (
          <RT.Trigger key={t.value} value={t.value} disabled={t.disabled} className={cx("ui-tab", value === t.value && "on")}>
            {t.label}
            {t.count !== undefined && <span className="ui-tab-count">{t.count}</span>}
          </RT.Trigger>
        ))}
      </RT.List>
    </RT.Root>
  );
}
