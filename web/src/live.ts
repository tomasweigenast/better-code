import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "./api";
import type { BusEvent, Snapshot } from "./types";

const TRACE_LEN = 48; // samples kept per agent (one per poll)
const POLL_MS = 2000;
const FEED_LEN = 400;

export type Traces = Record<string, number[]>;

export interface Live {
  snap: Snapshot | null;
  connected: boolean;
  error: string | null;
  feed: BusEvent[];
  traces: Traces;
  refresh: () => void;
}

// useLive keeps the snapshot fresh (poll + refetch on bus events), the event
// feed, and per-agent output-rate traces derived from the byte counters.
export function useLive(): Live {
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const [connected, setConnected] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [feed, setFeed] = useState<BusEvent[]>([]);
  const [traces, setTraces] = useState<Traces>({});
  const last = useRef<Record<string, number>>({});
  const timer = useRef<number | undefined>(undefined);

  const load = useCallback(async (sample: boolean) => {
    try {
      const s = await api.snapshot();
      setSnap(s);
      setError(null);
      if (sample) {
        setTraces((prev) => {
          const next: Traces = {};
          for (const p of s.projects) {
            for (const a of p.agents) {
              const before = last.current[a.id];
              const delta = before === undefined ? 0 : Math.max(0, a.output - before);
              last.current[a.id] = a.output;
              const t = prev[a.id] ?? new Array(TRACE_LEN).fill(0);
              next[a.id] = [...t.slice(1), delta];
            }
          }
          return next;
        });
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, []);

  const refresh = useCallback(() => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => load(false), 250);
  }, [load]);

  useEffect(() => {
    load(true);
    const id = window.setInterval(() => load(true), POLL_MS);
    return () => window.clearInterval(id);
  }, [load]);

  useEffect(() => {
    let es: EventSource | null = null;
    let retry: number | undefined;
    const open = () => {
      es = new EventSource("/api/events");
      es.onopen = () => setFeed([]); // the server replays recent events first
      es.addEventListener("hello", () => setConnected(true));
      es.onmessage = (m) => {
        try {
          const e = JSON.parse(m.data) as BusEvent;
          setFeed((f) => [e, ...f].slice(0, FEED_LEN));
          refresh();
        } catch {
          /* ignore malformed */
        }
      };
      es.onerror = () => {
        setConnected(false);
        es?.close();
        retry = window.setTimeout(open, 2000);
      };
    };
    open();
    return () => {
      es?.close();
      window.clearTimeout(retry);
    };
  }, [refresh]);

  return { snap, connected, error, feed, traces, refresh };
}
