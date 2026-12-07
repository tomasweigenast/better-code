import { api } from "../api";
import { ago, liveLine } from "../format";
import type { LiveSession } from "../types";

// allow / deny answer Claude's permission dialog with Enter / Esc.
export const allow = (id: string) => api.input(id, "\r");
export const deny = (id: string) => api.input(id, "\x1b");

// PermissionBanner shows a pending permission request with Allow / Deny.
export function PermissionBanner({ id, live, onChanged }: { id: string; live?: LiveSession; onChanged: () => void }) {
  const p = live?.permission;
  if (!p) return null;
  return (
    <div className="decide permission" role="alert">
      <p>
        <strong>Claude needs permission: {p.tool}</strong>
        {p.since && <span className="muted"> · {ago(p.since)}</span>}
      </p>
      {p.summary && <pre className="mono">{p.summary}</pre>}
      <div className="row">
        <button className="btn ok" onClick={() => allow(id).then(onChanged)}>Allow</button>
        <button className="btn" onClick={() => deny(id).then(onChanged)}>Deny</button>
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
      {line && <p className="muted mono">{line}{live.model ? ` · ${live.model}` : ""}</p>}
      {live.error && <p className="error">{live.error}</p>}
      {td && td.total > 0 && (
        <div className="todo-progress" title={td.current || `${td.done}/${td.total} done`}>
          <progress max={td.total} value={td.done} /> <span className="muted">{td.done}/{td.total}{td.current ? ` · ${td.current}` : ""}</span>
        </div>
      )}
      {live.diff && live.diff.files > 0 && (
        <details>
          <summary className="muted">Last turn: {live.diff.files} files +{live.diff.added} −{live.diff.removed}</summary>
          {live.diff.stat && <pre className="mono">{live.diff.stat}</pre>}
        </details>
      )}
    </div>
  );
}
