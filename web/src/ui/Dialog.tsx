import { useRef, type ReactNode } from "react";
import { Dialog as RD } from "radix-ui";
import { X } from "lucide-react";
import { cx } from "./cx";

export interface DialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: ReactNode;
  description?: ReactNode;
  children?: ReactNode;
  /** Buttons, right-aligned under the body. */
  footer?: ReactNode;
  size?: "sm" | "md" | "lg";
  className?: string;
}

// Dialog is a modal: focus is trapped, Escape and the × close it, and the
// first focusable element gets focus when it opens.
// Focus goes back to whatever opened it when it closes, with or without a
// Radix trigger (a controlled dialog would otherwise leave focus on the body).
export function Dialog({ open, onOpenChange, title, description, children, footer, size = "md", className }: DialogProps) {
  const opener = useRef<HTMLElement | null>(null);
  const wasOpen = useRef(false);
  // Read during render: an autoFocus field inside the content takes focus at
  // commit, so by the time an effect runs the opener is already gone.
  if (open && !wasOpen.current) opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  wasOpen.current = open;
  return (
    <RD.Root open={open} onOpenChange={onOpenChange}>
      <RD.Portal>
        <RD.Overlay className="ui-dialog-overlay" />
        <RD.Content className={cx("ui-dialog", `size-${size}`, className)}
          onCloseAutoFocus={(e) => {
            const el = opener.current;
            opener.current = null;
            if (el?.isConnected) {
              e.preventDefault();
              el.focus();
            }
          }}>
          <header className="ui-dialog-head">
            <div className="ui-dialog-titles">
              <RD.Title className="ui-dialog-title">{title}</RD.Title>
              {description && <RD.Description className="ui-dialog-desc">{description}</RD.Description>}
            </div>
            <RD.Close className="ui-icon-btn" aria-label="Close" title="Close"><X size={16} aria-hidden /></RD.Close>
          </header>
          <div className="ui-dialog-body">{children}</div>
          {footer && <footer className="ui-dialog-foot">{footer}</footer>}
        </RD.Content>
      </RD.Portal>
    </RD.Root>
  );
}
