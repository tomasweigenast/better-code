import type { Tone } from "./GraphCards";

// Which step chips fit in one stage row (`plain` chips have no state glyph). Chips never shrink: when they do not
// all fit, the ones that matter most stay and the rest go behind "+N".

const GAP = 3;
const MORE = 30; // the "+N" chip
const MAX_CHIP = 104; // same as .gh-chip max-width

// Failures first, so a failed check is never hidden behind "+N".
const PRIORITY: Tone[] = ["failed", "fix", "waiting", "working", "stopped", "done", "pending"];

export function chipWidth(label: string, glyph: boolean): number {
  return Math.min(MAX_CHIP, Math.ceil(14 + (glyph ? 13 : 0) + label.length * 6.1));
}

export function fitSteps<T extends { label: string; tone: Tone; plain?: boolean; selected?: boolean }>(items: T[], width: number): { shown: T[]; hidden: T[] } {
  const w = items.map((x) => chipWidth(x.label, x.tone !== "pending" && !x.plain) + GAP);
  if (w.reduce((a, b) => a + b, 0) - GAP <= width) return { shown: items, hidden: [] };
  const rank = (i: number) => (items[i].selected ? -1 : PRIORITY.indexOf(items[i].tone));
  const order = items.map((_, i) => i).sort((a, b) => rank(a) - rank(b) || a - b);
  const keep = new Set<number>();
  let left = width - MORE;
  for (const i of order) {
    if (w[i] > left && keep.size > 0) continue;
    keep.add(i);
    left -= w[i];
  }
  return { shown: items.filter((_, i) => keep.has(i)), hidden: items.filter((_, i) => !keep.has(i)) };
}
