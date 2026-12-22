import type { MouseEvent as RMouseEvent, ReactNode } from "react";
import { CircleCheck, CircleDashed, CircleSlash, CircleX, LoaderCircle, CirclePause, Undo2 } from "../ui";
import { cx } from "../ui/cx";

// Shared pieces of the GitHub Actions style graphs: the status icon (shape
// and word, never colour alone) and the small chips for steps and commits.

export type Tone = "waiting" | "working" | "done" | "failed" | "stopped" | "pending" | "fix";

export const TONE_WORD: Record<Tone, string> = {
  waiting: "waiting", working: "running", done: "done", failed: "failed", stopped: "stopped", pending: "pending", fix: "sent fixes back",
};

const ICON: Record<Tone, typeof CircleCheck> = {
  waiting: CirclePause, working: LoaderCircle, done: CircleCheck, failed: CircleX, stopped: CircleSlash, pending: CircleDashed, fix: Undo2,
};

// Priority when a card holds several stages: the one that needs you first.
const ORDER: Tone[] = ["waiting", "working", "failed", "fix", "stopped", "pending", "done"];
export function worstTone(tones: Tone[]): Tone {
  return ORDER.find((t) => tones.includes(t)) ?? "pending";
}

export function StatusIcon({ tone, word }: { tone: Tone; word?: string }) {
  const Icon = ICON[tone];
  const label = word ?? TONE_WORD[tone];
  return (
    <span className={`gh-icon t-${tone}`} role="img" aria-label={label} title={label}>
      <Icon size={16} strokeWidth={2.2} aria-hidden />
    </span>
  );
}

// A chip's leading glyph repeats its state in text, so colour is never the only cue.
const GLYPH: Record<Tone, string> = { waiting: "‖", working: "●", done: "✓", failed: "✕", stopped: "–", pending: "", fix: "↺" };

export function Chip({ tone, onClick, title, children, label, pressed }: {
  tone: Tone; onClick?: (e: RMouseEvent<HTMLButtonElement>) => void; title: string; children: ReactNode; label?: string; pressed?: boolean;
}) {
  return (
    <button type="button" className={cx("gh-chip", `t-${tone}`, pressed && "selected")} onClick={onClick}
      title={title} aria-label={label ?? title} aria-pressed={pressed}>
      {GLYPH[tone] && <span className="gh-glyph" aria-hidden>{GLYPH[tone]}</span>}
      <span className="gh-chip-name">{children}</span>
    </button>
  );
}

export function CommitChip({ tone, runs, onClick, title }: { tone: Tone; runs: number; onClick: (e: RMouseEvent<HTMLButtonElement>) => void; title: string }) {
  return (
    <button type="button" className={cx("gh-chip", `t-${tone}`)} onClick={onClick} title={title} aria-label={title}>
      <span className="gh-chip-name">commit{runs > 1 ? ` ×${runs}` : ""}</span>
    </button>
  );
}
