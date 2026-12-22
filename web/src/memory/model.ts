// Pure helpers for the project memory UI: the live feed, filtering, sorting,
// the text of an event and the selection of proposals. No React here, so the
// rules are tested in src/__tests__/memory.test.ts.
import type { BusEvent, Memory, MemoryEvent, MemoryType, Proposal, RecallMethod } from "../types";

export const MEMORY_EVENT = "bc.memory";
export const FEED_MAX = 200;

export const TYPE_LABEL: Record<MemoryType, string> = {
  decision: "Decision",
  convention: "Convention",
  gotcha: "Gotcha",
  fact: "Fact",
};

export const TYPES: MemoryType[] = ["decision", "convention", "gotcha", "fact"];

export const METHOD_LABEL: Record<RecallMethod, string> = {
  list: "Most recent",
  recent: "Most recent",
  text: "Found by text match",
  llm: "Picked by the memory model",
  none: "Nothing matched",
};

/** One feed line. key makes it unique so a replayed event is not shown twice. */
export interface FeedItem extends MemoryEvent {
  key: string;
}

export function feedKey(e: MemoryEvent): string {
  return [e.time, e.kind, e.id ?? "", e.proposal ?? "", e.query ?? "", e.title ?? ""].join("|");
}

/**
 * memoryEvent returns the bc.memory payload of a bus event that belongs to the
 * project, or null. A project is matched by its root, or by its memory key
 * (the `project` field) once the page has learned it from the API.
 */
export function memoryEvent(b: BusEvent, root: string, key = ""): MemoryEvent | null {
  if (b.name !== MEMORY_EVENT || !b.payload) return null;
  const e = b.payload as unknown as MemoryEvent;
  if (!e.kind) return null;
  const same = (e.root ?? "") === root || (key !== "" && e.project === key);
  return same ? e : null;
}

const LIST_KINDS = new Set(["saved", "updated", "pinned", "deleted", "approved"]);
const PROPOSAL_KINDS = new Set(["proposed", "approved", "rejected"]);

/**
 * newMemoryEvents takes every bus event not seen before, oldest first, however
 * many arrived in one batch and wherever a memory event sits among them. seen
 * remembers the event objects handled so far; the buffer may be trimmed at the
 * old end without losing the new ones. It says which lists must be reloaded.
 */
export function newMemoryEvents(bus: BusEvent[], seen: WeakSet<BusEvent>, root: string, key = ""): {
  events: MemoryEvent[];
  refresh: { list: boolean; proposals: boolean };
} {
  const events: MemoryEvent[] = [];
  const refresh = { list: false, proposals: false };
  for (let i = bus.length - 1; i >= 0; i--) {
    const b = bus[i];
    if (seen.has(b)) continue;
    seen.add(b);
    const e = memoryEvent(b, root, key);
    if (!e) continue;
    events.push(e);
    if (LIST_KINDS.has(e.kind)) refresh.list = true;
    if (PROPOSAL_KINDS.has(e.kind)) refresh.proposals = true;
  }
  return { events, refresh };
}

/** shorten cuts a text to max characters on a word boundary, with an ellipsis. */
export function shorten(text: string, max = 80): string {
  const one = text.replace(/\s+/g, " ").trim();
  if (one.length <= max) return one;
  const cut = one.slice(0, max);
  const sp = cut.lastIndexOf(" ");
  return `${(sp > max * 0.5 ? cut.slice(0, sp) : cut).trimEnd()}…`;
}

/**
 * reduceFeed prepends e to items (newest first), skips an event already in
 * the feed and keeps at most max items. It returns the same array when
 * nothing changes, so React does not re-render.
 */
export function reduceFeed(items: FeedItem[], e: MemoryEvent, max = FEED_MAX): FeedItem[] {
  const key = feedKey(e);
  if (items.some((x) => x.key === key)) return items;
  return [{ ...e, key }, ...items].slice(0, max);
}

/**
 * Who did it, as one short phrase: "claude/sonnet · reviewer · stage api".
 * A part that repeats an earlier one (the role equal to the author, say) is left out.
 */
export function whoOf(e: { author?: string; stage?: string; role?: string; plan?: string }): string {
  const parts: string[] = [];
  const seen = new Set<string>();
  const add = (p: string) => {
    const k = p.trim().toLowerCase();
    if (!k || seen.has(k)) return;
    seen.add(k);
    parts.push(p.trim());
  };
  if (e.author) add(e.author);
  if (e.role && e.role !== "memory") add(e.role);
  if (e.stage) add(`stage ${e.stage}`);
  return parts.join(" · ");
}

/** The sentence a feed line shows for one event. */
export function eventText(e: MemoryEvent): string {
  const t = e.title ? `"${e.title}"` : "";
  switch (e.kind) {
    case "saved": return `saved ${t}`;
    case "updated": return `updated ${t}`;
    case "pinned": return `pinned ${t}`;
    case "deleted": return `deleted ${t}`;
    case "proposed": return `proposed ${t}`;
    case "approved": return `approved ${t}`;
    case "rejected": return `rejected ${t}`;
    case "recalled": {
      const n = e.count ?? 0;
      const q = e.query ? ` for "${shorten(e.query, 80)}"` : "";
      return `recalled ${n} ${n === 1 ? "memory" : "memories"}${q}${e.method ? ` (${(METHOD_LABEL[e.method] ?? e.method).toLowerCase()})` : ""}`;
    }
    case "extracting":
      if (e.role === "memory-scan") {
        return e.note === "done" ? "finished analyzing the codebase"
          : e.note?.startsWith("error") ? `could not finish analyzing the codebase (${e.note})` : "started analyzing the codebase";
      }
      return `extracting memories${e.stage ? ` from stage ${e.stage}` : ""}`;
    case "engram": return e.note ? `storage: ${e.note}` : "storage state changed";
  }
  return e.kind;
}

/** Filters memories by type and by a local text (used on top of a search). */
export function filterMemories(list: Memory[], f: { type?: MemoryType | "all"; text?: string }): Memory[] {
  const text = (f.text ?? "").trim().toLowerCase();
  return list.filter((m) => {
    if (f.type && f.type !== "all" && m.type !== f.type) return false;
    if (!text) return true;
    return m.title.toLowerCase().includes(text) || (m.content ?? "").toLowerCase().includes(text);
  });
}

/**
 * sortMemories puts pinned memories first and keeps the order otherwise. A
 * plain list (method "list") is newest first; a search keeps its ranking.
 */
export function sortMemories(list: Memory[], method: RecallMethod = "list"): Memory[] {
  const base = method === "list"
    ? [...list].sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at))
    : list;
  return [...base.filter((m) => m.pinned), ...base.filter((m) => !m.pinned)];
}

/** Counts memories per type, for the filter menu. */
export function countByType(list: Memory[]): Record<MemoryType, number> {
  const out: Record<MemoryType, number> = { decision: 0, convention: 0, gotcha: 0, fact: 0 };
  for (const m of list) if (m.type in out) out[m.type]++;
  return out;
}

/** Toggles one id in a selection (returns a new set). */
export function toggleId(sel: Set<string>, id: string): Set<string> {
  const next = new Set(sel);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  return next;
}

/** Keeps only ids that are still pending, so a selection never names a gone proposal. */
export function pruneSelection(sel: Set<string>, proposals: Proposal[]): Set<string> {
  const live = new Set(proposals.map((p) => p.id));
  const next = new Set([...sel].filter((id) => live.has(id)));
  return next.size === sel.size ? sel : next;
}

/** Splits batch results into what worked and what failed, with the reason. */
export function batchOutcome(results: { id: string; error?: string }[]): { ok: string[]; failed: { id: string; error: string }[] } {
  const ok: string[] = [];
  const failed: { id: string; error: string }[] = [];
  for (const r of results) {
    if (r.error) failed.push({ id: r.id, error: r.error });
    else ok.push(r.id);
  }
  return { ok, failed };
}

/** Human size for the text of a memory, e.g. "1.2k characters". */
export function sizeLabel(n: number): string {
  return n >= 1000 ? `${(n / 1000).toFixed(1)}k characters` : `${n} characters`;
}

/** Trims a text to a short excerpt on a word boundary. */
export function excerpt(text: string, max = 140): string {
  const one = text.replace(/```|\*\*|`|^\s*#+\s*|^\s*>\s?/gm, "").replace(/\s+/g, " ").trim();
  if (one.length <= max) return one;
  const cut = one.slice(0, max);
  const sp = cut.lastIndexOf(" ");
  return `${(sp > max * 0.6 ? cut.slice(0, sp) : cut).trimEnd()}…`;
}

/** Relative time: "just now", "5 min ago", "3 h ago", or a date. */
export function timeAgo(iso: string, now = Date.now()): string {
  const t = Date.parse(iso);
  if (!Number.isFinite(t)) return "";
  const s = Math.max(0, Math.round((now - t) / 1000));
  if (s < 45) return "just now";
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  return new Date(t).toLocaleDateString();
}
