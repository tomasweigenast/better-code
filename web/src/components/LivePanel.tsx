import { useState } from "react";
import { api } from "../api";
import { ago, liveLine } from "../format";
import type { LiveSession } from "../types";
import { Button, errText } from "../ui";

// allow / deny answer Claude's permission dialog with Enter / Esc.
export const allow = (id: string) => api.input(id, "\r");
export const deny = (id: string) => api.input(id, "\x1b");

// PermissionBanner shows a pending permission request with Allow / Deny.
export function PermissionBanner({ id, live, onChanged }: { id: string; live?: LiveSession; onChanged: () => void }) {
  const p = live?.permission;
  const [busy, setBusy] = useState<"allow" | "deny" | null>(null);
  const [err, setErr] = useState("");
  if (!p) return null;
  const answer = async (kind: "allow" | "deny") => {
    setBusy(kind);
    setErr("");
    try {
      await (kind === "allow" ? allow(id) : deny(id));
      onChanged();
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(null);
    }
  };
  return (
    <div className="decide permission" role="alert">
      <div className="decide-head">
        <strong>Claude needs permission</strong>
        <span className="decide-tool mono">{p.tool}</span>
        {p.since && <span className="muted small">{ago(p.since)}</span>}
      </div>
      {p.summary && <pre className="decide-pre mono">{p.summary}</pre>}
      {err && <p className="error">{err}</p>}
      <div className="decide-actions">
        <Button variant="ok" size="sm" busy={busy === "allow"} onClick={() => answer("allow")}>Allow</Button>
        <Button size="sm" busy={busy === "deny"} onClick={() => answer("deny")}>Deny</Button>
      </div>
    </div>
  );
}

// LiveInfo is a one-line summary of what the session is doing, its todo
// progress and the last turn's diff.
export function LiveInfo({ live }: { live?: LiveSession }) {
  if (!live) return null;
  const line = liveLine(live);
  const td = live.todos;
  return (
    <div className="live-info">
      {line && <p className="live-line mono">{line}{live.model ? <span className="live-model"> · {live.model}</span> : null}</p>}
      {live.error && <p className="error">{live.error}</p>}
      {td && td.total > 0 && (
        <div className="todo-progress" title={td.current || `${td.done}/${td.total} done`}>
          <progress max={td.total} value={td.done} aria-label="Todo progress" />
          <span className="muted small">{td.done}/{td.total}{td.current ? ` · ${td.current}` : ""}</span>
        </div>
      )}
      {live.diff && live.diff.files > 0 && (
        <details className="live-diff">
          <summary className="muted small">Last turn: {live.diff.files} files <span className="diff-add">+{live.diff.added}</span> <span className="diff-del">−{live.diff.removed}</span></summary>
          {live.diff.stat && <pre className="mono">{live.diff.stat}</pre>}
        </details>
      )}
    </div>
  );
}
