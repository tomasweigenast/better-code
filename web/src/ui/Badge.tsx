import type { ReactNode } from "react";
import { cx } from "./cx";

// Tone maps to the existing badge classes; the state tones are the same names
// the console uses (s-working, ...).
export type BadgeTone = "accent" | "neutral" | "warn" | "working" | "waiting" | "failed" | "done";

const TONE: Record<BadgeTone, string> = {
  accent: "",
  neutral: "neutral",
  warn: "warn",
  working: "s-working",
  waiting: "s-waiting",
  failed: "s-failed",
  done: "s-done",
};

export function Badge({ tone = "accent", children, title, className }: {
  tone?: BadgeTone; children: ReactNode; title?: string; className?: string;
}) {
  return <span className={cx("badge", TONE[tone], className)} title={title}>{children}</span>;
}
