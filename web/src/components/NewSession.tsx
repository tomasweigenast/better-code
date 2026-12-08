import { useEffect, useRef, useState } from "react";
import { api } from "../api";

export function NewSession({ suggestions, initial, onClose, onCreated }: {
  suggestions: string[]; initial: string; onClose: () => void; onCreated: (dir: string, id: string) => void;
}) {
  const [dir, setDir] = useState(initial);
  const [cmd, setCmd] = useState("");
  const [name, setName] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const first = useRef<HTMLInputElement>(null);

  useEffect(() => {
    first.current?.focus();
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setErr(null);
    try {
      const command = cmd.trim() ? cmd.trim().split(/\s+/) : undefined;
      const r = await api.newSession(dir.trim(), command, name.trim());
      onCreated(dir.trim(), r.id!);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  };

  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <form className="dialog" onSubmit={submit} aria-label="New session">
        <h2>Start a session</h2>
        <label className="field">
          <span>Directory</span>
          <input ref={first} value={dir} onChange={(e) => setDir(e.target.value)} list="bc-dirs" placeholder="/path/to/repo" required />
          <datalist id="bc-dirs">{suggestions.map((s) => <option key={s} value={s} />)}</datalist>
        </label>
        <label className="field">
          <span>Name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="Optional, e.g. backend-refactor (usable instead of the id)" />
        </label>
        <label className="field">
          <span>Command</span>
          <input value={cmd} onChange={(e) => setCmd(e.target.value)} placeholder="Leave empty to run Claude with bc's hooks" />
        </label>
        {err && <p className="error">{err}</p>}
        <div className="row end">
          <button type="button" className="btn ghost" onClick={onClose}>Cancel</button>
          <button className="btn primary" disabled={busy || !dir.trim()}>{busy ? "Starting…" : "Start session"}</button>
        </div>
      </form>
    </div>
  );
}
