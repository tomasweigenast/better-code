import { useState } from "react";
import type { MemoryConfig } from "../../types";
import { memory } from "../../api";
import { useEnableMemory, useMemoryStatus } from "../../memory/useMemory";
import { api } from "../../api";
import { useLoad } from "../../ui";
import { Button, Card, Field, Input, Select, StatusLine, Switch, useSave } from "../../ui";
import { EngineBadge, ENABLE_COPY, engineState } from "./MemoryState";

// MemoryCard is the Memory part of Settings > General: the storage state,
// enable and disable, and the two switches the daemon reads on each use. The
// model (backend and model) is editable too, since config.yml holds it.
export function MemoryCard({ onChanged }: { onChanged: () => void }) {
  const st = useMemoryStatus([]);
  const s = st.status;
  const state = engineState(s);
  const en = useEnableMemory(() => { st.reload(); onChanged(); });
  const save = useSave();
  const [model, setModel] = useState<{ backend: string; model: string } | null>(null);
  const backends = useLoad(() => api.backends({}).then((list) => list.map((b) => ({ name: b.name }))));

  // write reads the config fresh, changes the memory part and saves it, so
  // other settings on the page are not overwritten with stale values.
  const write = (patch: Partial<MemoryConfig>, done = "Saved") => save.run(async () => {
    await memory.config(patch);
    st.reload();
    onChanged();
  }, done);

  const on = !!s?.enabled;
  const [armOff, setArmOff] = useState(false);
  // Set after "Keep it on", so focus goes back to the button that asked.
  const [kept, setKept] = useState(false);
  const cur = model ?? { backend: s?.backend ?? "", model: s?.model ?? "" };
  const changedModel = model !== null && (model.backend !== (s?.backend ?? "") || model.model !== (s?.model ?? ""));

  return (
    <Card title="Memory" actions={s ? <EngineBadge s={s} /> : undefined}>
      <p className="muted small">
        Per-project memory: decisions, conventions, gotchas and facts that agents save and later agents recall.
        {" "}{ENABLE_COPY.body}
      </p>

      {!s && st.error && <p className="error" role="alert">{st.error}</p>}
      {!s && !st.error && <p className="muted small" role="status">Loading…</p>}

      {s && (
        <dl className="mem-facts mem-facts-card">
          <dt>Storage</dt><dd>{state === "running" ? "engram is running" : state === "off" ? "off" : s.engram.error ? `not running: ${s.engram.error}` : "starting"}</dd>
          <dt>Engine version</dt><dd className="mono">{s.version}</dd>
          {s.engram.pid ? <><dt>Process</dt><dd className="mono">pid {s.engram.pid}{s.engram.restarts ? `, restarted ${s.engram.restarts}×` : ""}</dd></> : null}
          <dt>Binary</dt><dd className="mono" title={s.binary}>{s.installed ? s.binary : "not installed yet"}</dd>
        </dl>
      )}

      <div className="mem-card-actions">
        {on && armOff ? (
          <span className="mem-confirm" role="group" aria-label="Confirm turning memory off">
            <span>Turn memory off for every project? Stored memories are kept; agents stop using them.</span>
            <Button variant="danger" busy={en.busy} disabled={en.busy} onClick={() => { setArmOff(false); en.run("disable"); }}>Turn off</Button>
            <Button variant="ghost" autoFocus onClick={() => { setKept(true); setArmOff(false); }}>Keep it on</Button>
          </span>
        ) : on ? (
          <Button variant="danger-ghost" autoFocus={kept} busy={en.busy} disabled={en.busy} onClick={() => setArmOff(true)}>
            {en.busy ? `Turning off… ${en.elapsed}s` : "Turn memory off"}
          </Button>
        ) : (
          <Button variant="primary" busy={en.busy} disabled={en.busy || !s} onClick={() => en.run("enable")}>
            {en.busy ? `Downloading and starting… ${en.elapsed}s` : "Enable memory"}
          </Button>
        )}
        {en.error && <p className="error" role="alert">{en.error}</p>}
      </div>

      <div className="mem-switches">
        <Switch checked={!!s?.extract} disabled={!on || save.busy} onCheckedChange={(v) => write({ extract: v }, v ? "Proposals on" : "Proposals off")}
          label="Propose memories when a run finishes"
          description="A small model reads each finished stage or session and proposes memories. Nothing is saved until you approve it." />
        <Switch checked={!!s?.llm_recall} disabled={!on || save.busy} onCheckedChange={(v) => write({ llm_recall: v }, v ? "Model search on" : "Model search off")}
          label="Let the model pick memories when a text search finds little"
          description="Model search always runs through the claude CLI and uses your Claude account. A search with it usually takes 5–10 s, up to about 30 s." />
      </div>

      <div className="form-grid">
        <Field label="Proposals backend" hint="Runs the model that proposes memories from finished runs. Model search does not use it.">
          {(f) => (
            <Select aria-describedby={f.describedBy} aria-label="Proposals backend" block disabled={!on}
              value={cur.backend} onChange={(v) => setModel({ ...cur, backend: v })}
              options={backendOptions(cur.backend, backends.data?.map((b) => b.name) ?? [])} />
          )}
        </Field>
        <Field label="Model" hint="Used for proposals. Model search uses it too when the backend is claude, and haiku otherwise.">
          {(f) => <Input id={f.id} mono value={cur.model} disabled={!on} aria-describedby={f.describedBy}
            onChange={(e) => setModel({ ...cur, model: e.target.value })} />}
        </Field>
      </div>
      {s && s.llm_cost_usd !== undefined && (
        <p className="muted small">Model searches have cost ${s.llm_cost_usd.toFixed(4)} since the daemon started. Proposals are not included.</p>
      )}
      <div className="savebar">
        <Button variant="ghost" disabled={!changedModel || save.busy}
          onClick={() => { const m = model!; write({ backend: m.backend.trim(), model: m.model.trim() }).then(() => setModel(null)); }}>
          Save model
        </Button>
        <StatusLine status={save.status} />
      </div>
      {s && !s.enabled && <p className="muted small">Turn memory on to change its settings.</p>}
    </Card>
  );
}

// backendOptions lists the known backends, keeping the current value even when unknown.
function backendOptions(current: string, known: string[]) {
  const names = [...new Set([...(current ? [current] : []), ...known])];
  return names.map((n) => ({ value: n, label: n }));
}
