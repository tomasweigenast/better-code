import { useState } from "react";
import { AgentPicker, type AgentValue } from "./AgentPicker";
import type { BackendInfo } from "../types";

// SwitchAgent picks the agent that takes over a running, stalled or stopped
// run. withExecutor adds the stage executor (session or headless).
export function SwitchAgent({ backends, initial, withExecutor, executor: initialExecutor, label = "Switch agent", onSubmit, onCancel }: {
  backends: BackendInfo[];
  initial?: Partial<AgentValue>;
  withExecutor?: boolean;
  executor?: string;
  label?: string;
  onSubmit: (v: AgentValue & { executor?: string }) => void;
  onCancel: () => void;
}) {
  const [value, setValue] = useState<AgentValue>({ backend: initial?.backend ?? "", model: initial?.model ?? "", effort: initial?.effort ?? "" });
  const [executor, setExecutor] = useState(initialExecutor ?? "");
  return (
    <form className="switch-agent" onSubmit={(e) => {
      e.preventDefault();
      onSubmit({ ...value, ...(withExecutor && executor ? { executor } : {}) });
    }}>
      <div className="agent-grid">
        {withExecutor && (
          <label>Executor
            <select value={executor} onChange={(e) => setExecutor(e.target.value)}>
              <option value="session">session (claude terminal)</option>
              <option value="headless">headless (backend)</option>
            </select>
          </label>
        )}
        <AgentPicker backends={backends} value={value} onChange={(patch) => setValue({ ...value, ...patch })}
          showBackend={!withExecutor || executor !== "session"} backendDefault="claude" />
      </div>
      <div className="row">
        <button className="mini primary">{label}</button>
        <button type="button" className="mini" onClick={onCancel}>Cancel</button>
      </div>
    </form>
  );
}
