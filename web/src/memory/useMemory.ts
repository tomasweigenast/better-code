import { useCallback, useEffect, useRef, useState } from "react";
import { memory } from "../api";
import { errText } from "../ui";
import type { BusEvent, Memory, MemoryEvent, MemoryList, MemoryStatus, MemoryType, Proposal } from "../types";
import { FEED_MAX, feedKey, filterMemories, newMemoryEvents, reduceFeed, sortMemories, type FeedItem } from "./model";

const STATUS_POLL_MS = 5000;
const SEARCH_DEBOUNCE_MS = 250;
const RELOAD_DEBOUNCE_MS = 300;

/** Status of the memory (enabled, storage engine), polled and refreshed by engram events. */
export function useMemoryStatus(bus: BusEvent[]) {
  const [status, setStatus] = useState<MemoryStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => {
    memory.status().then((s) => { setStatus(s); setError(null); }, (e) => setError(errText(e)));
  }, []);
  useEffect(() => {
    load();
    const id = window.setInterval(load, STATUS_POLL_MS);
    return () => window.clearInterval(id);
  }, [load]);
  // Every new event is looked at, not only the newest: a batch may hold several.
  const seen = useRef(new WeakSet<BusEvent>());
  useEffect(() => {
    const { events } = newMemoryEvents(bus, seen.current, "", "*");
    if (events.some((e) => e.kind === "engram")) load();
  }, [bus, load]);
  return { status, error, reload: load, setStatus };
}

/** Enable (downloads and starts the engine) with progress seconds and an error. */
export function useEnableMemory(onDone: () => void) {
  const [busy, setBusy] = useState(false);
  const [elapsed, setElapsed] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const run = async (action: "enable" | "disable") => {
    setBusy(true);
    setError(null);
    const t0 = Date.now();
    const id = window.setInterval(() => setElapsed(Math.round((Date.now() - t0) / 1000)), 500);
    try {
      if (action === "enable") await memory.enable();
      else await memory.disable();
      onDone();
    } catch (e) {
      setError(errText(e));
    } finally {
      window.clearInterval(id);
      setBusy(false);
      setElapsed(0);
    }
  };
  return { busy, elapsed, error, run, clearError: () => setError(null) };
}

export interface ProjectMemory {
  query: string;
  setQuery: (q: string) => void;
  type: MemoryType | "all";
  setType: (t: MemoryType | "all") => void;
  /** Filtered and sorted memories for the list. */
  memories: Memory[];
  /** Raw search or list result (with how it was found). */
  list: MemoryList | null;
  listError: string | null;
  /** A list or search request is in flight. */
  searching: boolean;
  /** Seconds the current request has been running (shows progress on slow searches). */
  elapsed: number;
  proposals: Proposal[] | null;
  proposalsError: string | null;
  feed: FeedItem[];
  reloadProposals: () => void;
  reloadList: () => void;
}

/**
 * useProjectMemory loads one project's memory: the list or search (debounced,
 * the stale request is aborted), its pending proposals and the activity feed.
 * Memory events on the bus for this root refresh what they change, so new
 * memories and proposals appear without a reload.
 */
export function useProjectMemory(root: string, bus: BusEvent[], active: boolean): ProjectMemory {
  const [query, setQuery] = useState("");
  const [type, setType] = useState<MemoryType | "all">("all");
  const [list, setList] = useState<MemoryList | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  const [searching, setSearching] = useState(false);
  const [started, setStarted] = useState(0);
  const [elapsed, setElapsed] = useState(0);
  const [listTick, setListTick] = useState(0);
  const [proposals, setProposals] = useState<Proposal[] | null>(null);
  const [proposalsError, setProposalsError] = useState<string | null>(null);
  const [propTick, setPropTick] = useState(0);
  const [feed, setFeed] = useState<FeedItem[]>([]);
  const [resync, setResync] = useState(0);
  // The memory key of this project (the `project` field of its events), learned
  // from the API; events match by root or by this key.
  const keyRef = useRef("");
  const rootRef = useRef(root);
  rootRef.current = root;

  // Reset everything when the project changes.
  useEffect(() => {
    setList(null);
    setProposals(null);
    setFeed([]);
    setQuery("");
  }, [root]);

  // The activity so far (the server keeps a ring), then live events on top.
  useEffect(() => {
    if (!active) return;
    let alive = true;
    memory.activity(root).then((evs) => {
      if (!alive || !evs) return;
      if (evs[0]?.project) keyRef.current = evs[0].project;
      setFeed((prev) => mergeOlder(prev, evs));
    }, () => {});
    return () => { alive = false; };
  }, [root, active, resync]);

  // Each bus event is handled once, in order, even when several arrived in
  // one batch. A reset of the stream (a reconnect) reloads everything; the
  // replayed events that follow are de-duplicated by the feed.
  const seen = useRef(new WeakSet<BusEvent>());
  const hadBus = useRef(false);
  useEffect(() => {
    if (bus.length === 0) {
      if (hadBus.current) {
        setListTick((t) => t + 1);
        setPropTick((t) => t + 1);
        setResync((t) => t + 1);
      }
      hadBus.current = false;
      return;
    }
    hadBus.current = true;
    const { events, refresh } = newMemoryEvents(bus, seen.current, root, keyRef.current);
    if (events.length) setFeed((prev) => events.reduce((acc, e) => reduceFeed(acc, e), prev));
    if (refresh.list) setListTick((t) => t + 1);
    if (refresh.proposals) setPropTick((t) => t + 1);
  }, [bus, root]);

  // The list or search. A new query or a reload aborts the request in flight.
  const q = query.trim();
  useEffect(() => {
    if (!active) return;
    const ctl = new AbortController();
    const t = window.setTimeout(async () => {
      setSearching(true);
      setStarted(Date.now());
      setElapsed(0);
      try {
        const r = await memory.list(root, { q, signal: ctl.signal });
        if (ctl.signal.aborted) return;
        setList(r);
        if (r.hits?.[0]?.project) keyRef.current = r.hits[0].project;
        setListError(null);
      } catch (e) {
        if (ctl.signal.aborted) return;
        setListError(errText(e));
      } finally {
        if (!ctl.signal.aborted) setSearching(false);
      }
    }, q ? SEARCH_DEBOUNCE_MS : RELOAD_DEBOUNCE_MS * (listTick > 0 ? 1 : 0));
    return () => {
      ctl.abort();
      window.clearTimeout(t);
    };
  }, [root, q, listTick, active]);

  // Progress for slow answers (the model step can take seconds).
  useEffect(() => {
    if (!searching) return;
    const id = window.setInterval(() => setElapsed(Math.round((Date.now() - started) / 1000)), 500);
    return () => window.clearInterval(id);
  }, [searching, started]);

  // Proposals, debounced when several events arrive together.
  useEffect(() => {
    if (!active) return;
    let alive = true;
    const t = window.setTimeout(() => {
      memory.proposals(root).then((p) => {
        if (!alive) return;
        setProposals(p ?? []);
        setProposalsError(null);
      }, (e) => alive && setProposalsError(errText(e)));
    }, propTick > 0 ? RELOAD_DEBOUNCE_MS : 0);
    return () => {
      alive = false;
      window.clearTimeout(t);
    };
  }, [root, propTick, active]);

  const memories = list?.hits ? sortMemories(filterMemories(list.hits, { type }), list.method) : [];
  return {
    query, setQuery, type, setType, memories, list, listError, searching, elapsed,
    proposals, proposalsError, feed,
    reloadProposals: () => setPropTick((t) => t + 1),
    reloadList: () => setListTick((t) => t + 1),
  };
}

// mergeOlder appends the server's older activity (oldest first in evs) after
// the live items (newest first), skipping what the feed already has.
function mergeOlder(live: FeedItem[], evs: MemoryEvent[]): FeedItem[] {
  const seen = new Set(live.map((x) => x.key));
  const older: FeedItem[] = [];
  for (const e of [...evs].reverse()) {
    const key = feedKey(e);
    if (!seen.has(key)) {
      seen.add(key);
      older.push({ ...e, key });
    }
  }
  return [...live, ...older].slice(0, FEED_MAX);
}
