import { useEffect, useState } from "react";

export type Status = { ok: boolean; text: string } | null;

export function errText(e: unknown) {
  return e instanceof Error ? e.message : String(e);
}

// useSave runs a save, keeping its result message until the next edit.
export function useSave() {
  const [status, setStatus] = useState<Status>(null);
  const [busy, setBusy] = useState(false);
  const run = async (f: () => Promise<void>, done = "Saved") => {
    setBusy(true);
    setStatus(null);
    try {
      await f();
      setStatus({ ok: true, text: done });
    } catch (e) {
      setStatus({ ok: false, text: errText(e) });
    } finally {
      setBusy(false);
    }
  };
  return { status, setStatus, busy, run };
}

// useLoad fetches on mount and when deps change; reload() refetches.
export function useLoad<T>(load: () => Promise<T>, deps: unknown[] = []) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const reload = () => load().then((d) => { setData(d); setError(null); }, (e) => setError(errText(e)));
  useEffect(() => {
    reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
  return { data, error, reload };
}
