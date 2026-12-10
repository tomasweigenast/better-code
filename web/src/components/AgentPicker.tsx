import { useEffect, useState } from "react";
import { api } from "../api";
import type { BackendInfo } from "../types";

const CLAUDE: BackendInfo = {
  name: "claude", models: ["opus", "sonnet", "haiku"], efforts: ["low", "medium", "high", "xhigh", "max"],
};
const OTHER = "\u0000other";

// useBackends loads the backends available to a plan's project (or a
// project). Until it arrives (or if it fails) only the built-in claude
// backend is offered.
export function useBackends(q: { plan?: string; project?: string }): BackendInfo[] {
  const [list, setList] = useState<BackendInfo[]>([CLAUDE]);
  useEffect(() => {
    let live = true;
    api.backends(q).then((b) => live && b.length && setList(b)).catch(() => {});
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [q.plan, q.project]);
  return list;
}

export interface AgentValue { backend: string; model: string; effort: string }

// AgentPicker renders the Backend, Model and Effort fields as selects whose
// options follow the chosen backend. It renders bare labels so the parent
// grid lays them out. An empty value means "default", labelled by defaultLabel.
export function AgentPicker({ backends, value, onChange, disabled, showBackend = true, defaultLabel = "default", backendDefault = "default" }: {
  backends: BackendInfo[]; value: AgentValue; onChange: (patch: Partial<AgentValue>) => void;
  disabled?: boolean; showBackend?: boolean; defaultLabel?: string; backendDefault?: string;
}) {
  const backend = value.backend;
  const info = backends.find((b) => b.name === (backend || "claude")) ?? (backend ? { name: backend, models: [], efforts: [] } : CLAUDE);
  const known = backends.some((b) => b.name === backend);
  const inList = !value.model || info.models.includes(value.model);
  const [custom, setCustom] = useState(false);
  const showCustom = custom;
  const efforts = info.efforts;
  const effortOff = efforts.length === 0;

  const pickBackend = (name: string) => {
    const next = backends.find((b) => b.name === (name || "claude"));
    const patch: Partial<AgentValue> = { backend: name };
    if (value.model && !custom && !(next?.models ?? []).includes(value.model)) patch.model = "";
    if (value.effort && !(next?.efforts ?? []).includes(value.effort)) patch.effort = "";
    onChange(patch);
  };
  const pickModel = (v: string) => {
    if (v === OTHER) { setCustom(true); return; }
    setCustom(false);
    onChange({ model: v });
  };

  return (
    <>
      {showBackend && (
        <label>Backend
          <select disabled={disabled} value={backend} onChange={(e) => pickBackend(e.target.value)}>
            <option value="">{backendDefault}</option>
            {!known && backend && <option value={backend}>{backend} (not configured)</option>}
            {backends.map((b) => <option key={b.name} value={b.name}>{b.name}</option>)}
          </select>
        </label>
      )}
      <label>Model
        <select disabled={disabled} value={showCustom ? OTHER : value.model} onChange={(e) => pickModel(e.target.value)}>
          <option value="">{info.default_model ? `${defaultLabel} (${info.default_model})` : defaultLabel}</option>
          {!inList && !showCustom && <option value={value.model}>{value.model} (custom)</option>}
          {info.models.map((m) => <option key={m} value={m}>{m}</option>)}
          <option value={OTHER}>Other…</option>
        </select>
        {showCustom && (
          <input disabled={disabled} value={value.model} placeholder="Model id" aria-label="Custom model id" autoFocus
            onChange={(e) => onChange({ model: e.target.value.trim() })} />
        )}
      </label>
      <label>Effort
        <select disabled={disabled || effortOff} value={value.effort} onChange={(e) => onChange({ effort: e.target.value })}
          title={effortOff ? `${info.name} has no effort setting (its args do not use {effort})` : undefined}>
          <option value="">{info.default_effort ? `${defaultLabel} (${info.default_effort})` : defaultLabel}</option>
          {value.effort && !efforts.includes(value.effort) && <option value={value.effort}>{value.effort} (unavailable)</option>}
          {efforts.map((x) => <option key={x} value={x}>{x}</option>)}
        </select>
      </label>
    </>
  );
}
