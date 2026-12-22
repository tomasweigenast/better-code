import type { ReactNode } from "react";
import { Select as RS } from "radix-ui";
import { Check, ChevronDown } from "lucide-react";
import { cx } from "./cx";

export interface SelectOption<T extends string = string> {
  value: T;
  label: ReactNode;
  /** Options with the same group are listed under one heading, in order. */
  group?: string;
  disabled?: boolean;
  /** Native tooltip; defaults to the label when it is text. */
  title?: string;
}

export interface SelectProps<T extends string = string> {
  value: T;
  onChange: (value: T) => void;
  options: SelectOption<T>[];
  /** Shown when the value matches no option. */
  placeholder?: string;
  disabled?: boolean;
  id?: string;
  name?: string;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  "aria-describedby"?: string;
  invalid?: boolean;
  size?: "sm" | "md";
  /** Fill the container width (default: fit the selected label). */
  block?: boolean;
  className?: string;
}

// Radix forbids an empty-string item value, but "" is a real option in our
// config (e.g. "use the default"). It is mapped to a sentinel here and back.
const EMPTY = "\u0000empty";
const enc = (v: string) => (v === "" ? EMPTY : v);
const dec = (v: string) => (v === EMPTY ? "" : v);

const text = (n: ReactNode) => (typeof n === "string" || typeof n === "number" ? String(n) : undefined);

// Select is the one dropdown. The menu is at least as wide as the trigger and
// grows to fit long labels (up to the viewport); a truncated label keeps its
// full text in a native tooltip.
export function Select<T extends string = string>({
  value, onChange, options, placeholder, disabled, id, name, invalid, size = "md", block,
  className, ...aria
}: SelectProps<T>) {
  const selected = options.find((o) => o.value === value);
  const ungrouped = options.filter((o) => !o.group);
  const groups: [string, SelectOption<T>[]][] = [];
  for (const o of options) {
    if (!o.group) continue;
    const g = groups.find(([name]) => name === o.group);
    if (g) g[1].push(o);
    else groups.push([o.group, [o]]);
  }
  const item = (o: SelectOption<T>) => (
    <RS.Item
      key={o.value}
      value={enc(o.value)}
      disabled={o.disabled}
      title={o.title ?? text(o.label)}
      className="ui-select-item"
    >
      <RS.ItemText>{o.label}</RS.ItemText>
      <RS.ItemIndicator className="ui-select-check"><Check size={13} aria-hidden /></RS.ItemIndicator>
    </RS.Item>
  );
  return (
    <RS.Root value={selected ? enc(value) : ""} onValueChange={(v) => onChange(dec(v) as T)} disabled={disabled} name={name}>
      <RS.Trigger
        id={id}
        className={cx("ui-select", size === "sm" && "sm", block && "block", invalid && "invalid", className)}
        aria-invalid={invalid || undefined}
        title={selected ? (selected.title ?? text(selected.label)) : undefined}
        aria-label={aria["aria-label"]}
        aria-labelledby={aria["aria-labelledby"]}
        aria-describedby={aria["aria-describedby"]}
      >
        {/* Radix drops a className on Value, so the ellipsis goes on a wrapper. */}
        <span className="ui-select-value"><RS.Value placeholder={placeholder ?? "Select…"} /></span>
        <RS.Icon asChild><ChevronDown size={14} aria-hidden className="ui-select-chevron" /></RS.Icon>
      </RS.Trigger>
      <RS.Portal>
        <RS.Content position="popper" sideOffset={4} align="start" collisionPadding={8} className="ui-select-content">
          <RS.ScrollUpButton className="ui-select-scroll" />
          <RS.Viewport className="ui-select-viewport">
            {ungrouped.map(item)}
            {groups.map(([label, opts]) => (
              <RS.Group key={label}>
                <RS.Label className="ui-select-group">{label}</RS.Label>
                {opts.map(item)}
              </RS.Group>
            ))}
          </RS.Viewport>
          <RS.ScrollDownButton className="ui-select-scroll" />
        </RS.Content>
      </RS.Portal>
    </RS.Root>
  );
}
