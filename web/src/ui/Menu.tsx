import type { ReactNode } from "react";
import { DropdownMenu as DM } from "radix-ui";
import { cx } from "./cx";

export type MenuEntry =
  | { kind?: "item"; label: ReactNode; icon?: ReactNode; onSelect: () => void; disabled?: boolean; danger?: boolean; shortcut?: string }
  | { kind: "separator" }
  | { kind: "label"; label: string };

export interface MenuProps {
  /** The element that opens the menu; must forward its ref (the Button does). */
  trigger: ReactNode;
  items: MenuEntry[];
  align?: "start" | "center" | "end";
  /** Accessible name for the menu. */
  label: string;
}

// Menu is a dropdown of actions (secondary buttons go here when space runs out).
export function Menu({ trigger, items, align = "end", label }: MenuProps) {
  return (
    <DM.Root>
      <DM.Trigger asChild>{trigger}</DM.Trigger>
      <DM.Portal>
        <DM.Content className="ui-menu" align={align} sideOffset={6} collisionPadding={8} aria-label={label}>
          {items.map((it, i) => {
            if (it.kind === "separator") return <DM.Separator key={i} className="ui-menu-sep" />;
            if (it.kind === "label") return <DM.Label key={i} className="ui-menu-label">{it.label}</DM.Label>;
            return (
              <DM.Item
                key={i}
                disabled={it.disabled}
                onSelect={it.onSelect}
                className={cx("ui-menu-item", it.danger && "danger")}
              >
                {it.icon && <span className="ui-menu-icon" aria-hidden>{it.icon}</span>}
                <span className="ui-menu-text">{it.label}</span>
                {it.shortcut && <span className="ui-menu-shortcut" aria-hidden>{it.shortcut}</span>}
              </DM.Item>
            );
          })}
        </DM.Content>
      </DM.Portal>
    </DM.Root>
  );
}
