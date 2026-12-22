import { describe, expect, it } from "vitest";
import type { BusEvent, Memory, MemoryEvent, Proposal } from "../types";
import {
  batchOutcome, countByType, eventText, excerpt, feedKey, filterMemories, memoryEvent, newMemoryEvents, pruneSelection, reduceFeed,
  sortMemories, toggleId, whoOf, type FeedItem,
} from "../memory/model";
import { parseBlocks, inline } from "../memory/Rich";

const mem = (over: Partial<Memory> & { id: number }): Memory => ({
  project: "p", type: "fact", title: `m${over.id}`, content: "", pinned: false, revision: 1,
  created_at: "2026-12-20T10:00:00Z", updated_at: "2026-12-20T10:00:00Z", ...over,
});

const ev = (over: Partial<MemoryEvent> = {}): MemoryEvent => ({
  kind: "saved", project: "p", root: "/r/app", time: "2026-12-21T10:00:00Z", id: 1, title: "Use sqlite", ...over,
});

describe("memoryEvent", () => {
  const bus = (name: string, payload: unknown): BusEvent => ({ time: "t", session_id: "", name, payload: payload as Record<string, unknown> });

  it("takes only bc.memory events of the project root", () => {
    expect(memoryEvent(bus("bc.memory", ev()), "/r/app")?.kind).toBe("saved");
    expect(memoryEvent(bus("bc.memory", ev({ root: "/other" })), "/r/app")).toBeNull();
    expect(memoryEvent(bus("bc.ask", ev()), "/r/app")).toBeNull();
    expect(memoryEvent(bus("bc.memory", null), "/r/app")).toBeNull();
  });
});

describe("reduceFeed", () => {
  it("prepends newest first and keeps the list short", () => {
    let items: FeedItem[] = [];
    for (let i = 0; i < 5; i++) items = reduceFeed(items, ev({ id: i, time: `2026-12-21T10:00:0${i}Z` }), 3);
    expect(items).toHaveLength(3);
    expect(items[0].id).toBe(4);
    expect(items[2].id).toBe(2);
  });

  it("does not show the same event twice (a replay after reconnect)", () => {
    const a = reduceFeed([], ev());
    const b = reduceFeed(a, ev());
    expect(b).toBe(a);
  });

  it("keys differ for different events at the same second", () => {
    expect(feedKey(ev({ kind: "saved" }))).not.toBe(feedKey(ev({ kind: "updated" })));
  });
});

describe("eventText and whoOf", () => {
  it("describes each kind", () => {
    expect(eventText(ev())).toBe('saved "Use sqlite"');
    expect(eventText(ev({ kind: "proposed", title: "Retry on 429" }))).toBe('proposed "Retry on 429"');
    expect(eventText(ev({ kind: "recalled", count: 1, query: "db", method: "text" }))).toBe('recalled 1 memory for "db" (found by text match)');
    expect(eventText(ev({ kind: "recalled", count: 3, method: "llm" }))).toBe("recalled 3 memories (picked by the memory model)");
    // what a session gets when it starts
    expect(eventText(ev({ kind: "recalled", count: 2, method: "recent" }))).toBe("recalled 2 memories (most recent)");
    // a newer daemon may send a method this build does not know
    expect(eventText(ev({ kind: "recalled", count: 2, method: "vector" as never }))).toBe("recalled 2 memories (vector)");
    expect(eventText(ev({ kind: "engram", note: "restarted" }))).toBe("storage: restarted");
  });

  it("names the author, role and stage, skipping the memory role", () => {
    expect(whoOf({ author: "claude/sonnet", role: "memory", stage: "api" })).toBe("claude/sonnet · stage api");
    expect(whoOf({ author: "claude/sonnet", role: "reviewer" })).toBe("claude/sonnet · reviewer");
    expect(whoOf({})).toBe("");
  });
});

describe("filterMemories and sortMemories", () => {
  const list = [
    mem({ id: 1, type: "decision", title: "Use SQLite", updated_at: "2026-12-20T10:00:00Z" }),
    mem({ id: 2, type: "gotcha", title: "Rate limit", content: "429 after 10 req/s", updated_at: "2026-12-22T10:00:00Z" }),
    mem({ id: 3, type: "fact", title: "Ports", pinned: true, updated_at: "2026-12-01T10:00:00Z" }),
  ];

  it("filters by type and by text in title or content", () => {
    expect(filterMemories(list, { type: "gotcha" }).map((m) => m.id)).toEqual([2]);
    expect(filterMemories(list, { type: "all", text: "429" }).map((m) => m.id)).toEqual([2]);
    expect(filterMemories(list, { type: "all", text: "  sqlite " }).map((m) => m.id)).toEqual([1]);
    expect(filterMemories(list, { type: "all", text: "" })).toHaveLength(3);
  });

  it("puts pinned first, newest first for a plain list", () => {
    expect(sortMemories(list, "list").map((m) => m.id)).toEqual([3, 2, 1]);
  });

  it("keeps the ranking of a search and only moves pinned first", () => {
    expect(sortMemories(list, "text").map((m) => m.id)).toEqual([3, 1, 2]);
  });

  it("counts per type", () => {
    expect(countByType(list)).toEqual({ decision: 1, convention: 0, gotcha: 1, fact: 1 });
  });
});

describe("proposal selection and batch outcome", () => {
  const p = (id: string): Proposal => ({
    id, project: "p", status: "pending", type: "fact", title: id, content: "x", source: {}, created_at: "", updated_at: "",
  });

  it("toggles without mutating the old set", () => {
    const a = new Set<string>(["x"]);
    const b = toggleId(a, "y");
    expect([...b].sort()).toEqual(["x", "y"]);
    expect([...a]).toEqual(["x"]);
    expect([...toggleId(b, "x")]).toEqual(["y"]);
  });

  it("drops selected ids that are no longer pending", () => {
    const sel = new Set(["a", "gone"]);
    expect([...pruneSelection(sel, [p("a")])]).toEqual(["a"]);
    const same = new Set(["a"]);
    expect(pruneSelection(same, [p("a")])).toBe(same);
  });

  it("splits a batch into what worked and what failed with the reason", () => {
    expect(batchOutcome([{ id: "a" }, { id: "b", error: "no proposal" }])).toEqual({
      ok: ["a"], failed: [{ id: "b", error: "no proposal" }],
    });
  });
});

describe("text helpers", () => {
  it("cuts an excerpt on a word, with an ellipsis", () => {
    expect(excerpt("short text")).toBe("short text");
    const out = excerpt("word ".repeat(60), 40);
    expect(out.endsWith("…")).toBe(true);
    expect(out.length).toBeLessThanOrEqual(41);
  });
});

describe("Rich (agent text is never HTML)", () => {
  it("splits paragraphs, lists, quotes, headings and code fences", () => {
    const blocks = parseBlocks("# Title\n\nFirst line\nsecond line\n\n- a\n- b\n\n> quoted\n\n```\n<b>raw</b>\n```");
    expect(blocks.map((b) => b.kind)).toEqual(["h", "p", "ul", "quote", "code"]);
    expect(blocks[1]).toEqual({ kind: "p", text: "First line second line" });
    expect(blocks[4]).toEqual({ kind: "code", text: "<b>raw</b>" });
  });

  it("keeps markup as text in inline spans", () => {
    const nodes = inline("use `x` and **bold** <img src=x onerror=alert(1)>");
    const kinds = nodes.map((n) => (typeof n === "string" ? "text" : (n as { type: string }).type));
    expect(kinds).toEqual(["text", "code", "text", "strong", "text"]);
    expect(nodes[4]).toBe(" <img src=x onerror=alert(1)>");
  });
});

describe("newMemoryEvents (every bus event, in order, once)", () => {
  const ROOT = "/r/app";
  const memBus = (over: Partial<MemoryEvent>, time = "2026-12-21T10:00:00Z"): BusEvent => ({
    time, session_id: "", name: "bc.memory", payload: { ...ev(over), time } as unknown as Record<string, unknown>,
  });
  const other = (name = "bc.hook"): BusEvent => ({ time: "t", session_id: "s", name, payload: {} });

  it("takes a memory event in the middle of a batch (the newest event is not a memory one)", () => {
    // Newest first, as useLive keeps the feed: stage, memory, stage, stage.
    const bus = [other("bc.plan"), memBus({ kind: "saved", id: 9, title: "Decision A1" }), other("bc.delegate"), other("bc.plan")];
    const seen = new WeakSet<BusEvent>();
    const out = newMemoryEvents(bus, seen, ROOT);
    expect(out.events.map((e) => e.title)).toEqual(["Decision A1"]);
    expect(out.refresh).toEqual({ list: true, proposals: false });
  });

  it("handles a batch with a proposal and a save together, each once, oldest first", () => {
    const bus = [
      memBus({ kind: "proposed", proposal: "p1", title: "Proposal A1" }, "2026-12-21T10:00:02Z"),
      memBus({ kind: "saved", id: 3, title: "Decision A1" }, "2026-12-21T10:00:01Z"),
    ];
    const seen = new WeakSet<BusEvent>();
    const out = newMemoryEvents(bus, seen, ROOT);
    expect(out.events.map((e) => e.kind)).toEqual(["saved", "proposed"]);
    expect(out.refresh).toEqual({ list: true, proposals: true });
    expect(newMemoryEvents(bus, seen, ROOT).events).toEqual([]);
  });

  it("keeps working when the buffer is trimmed at the old end", () => {
    const seen = new WeakSet<BusEvent>();
    const first = memBus({ kind: "saved", id: 1, title: "one" }, "2026-12-21T10:00:01Z");
    newMemoryEvents([first], seen, ROOT);
    // The buffer drops the oldest entry and a new one arrives.
    const second = memBus({ kind: "proposed", proposal: "p2", title: "two" }, "2026-12-21T10:00:05Z");
    const out = newMemoryEvents([second], seen, ROOT);
    expect(out.events.map((e) => e.title)).toEqual(["two"]);
    expect(out.refresh.proposals).toBe(true);
  });

  it("after a reconnect (buffer reset, then replay) the feed does not show an event twice", () => {
    const seen = new WeakSet<BusEvent>();
    const a = memBus({ kind: "saved", id: 1, title: "one" }, "2026-12-21T10:00:01Z");
    const b = memBus({ kind: "saved", id: 2, title: "two" }, "2026-12-21T10:00:02Z");
    let feed: FeedItem[] = [];
    const apply = (bus: BusEvent[]) => {
      const { events } = newMemoryEvents(bus, seen, ROOT);
      feed = events.reduce((acc, e) => reduceFeed(acc, e), feed);
    };
    apply([b, a]);
    // reconnect: the replayed copies are new objects with the same content
    const replay = [memBus({ kind: "saved", id: 2, title: "two" }, "2026-12-21T10:00:02Z"), memBus({ kind: "saved", id: 1, title: "one" }, "2026-12-21T10:00:01Z")];
    apply(replay);
    expect(feed.map((f) => f.title)).toEqual(["two", "one"]);
  });

  it("matches events by the memory key when the root spelling differs", () => {
    const bus = [{ time: "t", session_id: "", name: "bc.memory", payload: { kind: "saved", project: "repo-5b9d", root: "/private/tmp/x", title: "k" } as unknown as Record<string, unknown> }];
    expect(newMemoryEvents(bus, new WeakSet(), "/tmp/x").events).toEqual([]);
    expect(newMemoryEvents(bus, new WeakSet(), "/tmp/x", "repo-5b9d").events).toHaveLength(1);
  });

  it("ignores events of other projects", () => {
    const bus = [memBus({ kind: "saved", root: "/other" })];
    expect(newMemoryEvents(bus, new WeakSet(), ROOT).events).toEqual([]);
  });
});

describe("feed text", () => {
  it("shows a long recall brief in one truncated line", () => {
    const brief = "[STAGE:A1] Write the output for stage A1. ".repeat(10);
    const text = eventText(ev({ kind: "recalled", count: 2, query: brief, method: "text" }));
    expect(text.length).toBeLessThan(140);
    expect(text).toContain("…");
    expect(text).toContain("recalled 2 memories");
  });

  it("names an actor once (role equal to author, stage last)", () => {
    expect(whoOf({ author: "implement", role: "implement", stage: "A1" })).toBe("implement · stage A1");
    expect(whoOf({ author: "fake/fake-model", role: "implement" })).toBe("fake/fake-model · implement");
  });
});
