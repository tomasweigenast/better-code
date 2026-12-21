import type { ReactNode } from "react";
import { Tooltip as RT } from "radix-ui";

export interface TooltipProps {
  /** Text or short content. When empty, children render unchanged. */
  content: ReactNode;
  /** One element that forwards its ref (the Button and IconButton do). */
  children: ReactNode;
  side?: "top" | "right" | "bottom" | "left";
}

// Tooltip shows on hover and keyboard focus. Provider is included, so no app
// root setup is needed.
export function Tooltip({ content, children, side = "top" }: TooltipProps) {
  if (content === undefined || content === null || content === "" || content === false) return <>{children}</>;
  return (
    <RT.Provider delayDuration={350} skipDelayDuration={150}>
      <RT.Root>
        <RT.Trigger asChild>{children}</RT.Trigger>
        <RT.Portal>
          <RT.Content side={side} sideOffset={6} collisionPadding={8} className="ui-tooltip">
            {content}
            <RT.Arrow className="ui-tooltip-arrow" />
          </RT.Content>
        </RT.Portal>
      </RT.Root>
    </RT.Provider>
  );
}
