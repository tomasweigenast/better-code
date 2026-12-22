import { useState } from "react";
import { AgentPicker, type AgentValue } from "./AgentPicker";
import { Button, Field, Select } from "../ui";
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
      <div className="pane-grid">
        {withExecutor && (
          <Field label="Executor">
            {({ id }) => (
              <Select id={id} block value={executor} onChange={setExecutor} options={[
                { value: "session", label: "session (claude terminal)" },
                { value: "headless", label: "headless (backend)" },
              ]} />
            )}
          </Field>
        )}
        <AgentPicker backends={backends} value={value} onChange={(patch) => setValue({ ...value, ...patch })}
          showBackend={!withExecutor || executor !== "session"} backendDefault="claude" />
      </div>
      <div className="pane-actions">
        <Button size="sm" variant="primary" type="submit">{label}</Button>
        <Button size="sm" onClick={onCancel}>Cancel</Button>
      </div>
    </form>
  );
}
