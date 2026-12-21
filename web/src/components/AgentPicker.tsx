import { useEffect, useState } from "react";
import { api } from "../api";
import type { BackendInfo } from "../types";
import { Field, Input, Select, type SelectOption } from "../ui";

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
// options follow the chosen backend. It renders bare fields so the parent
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

  const backendOpts: SelectOption[] = [
    { value: "", label: backendDefault },
    ...(!known && backend ? [{ value: backend, label: `${backend} (not configured)` }] : []),
    ...backends.map((b) => ({ value: b.name, label: b.name })),
  ];
  const modelOpts: SelectOption[] = [
    { value: "", label: info.default_model ? `${defaultLabel} (${info.default_model})` : defaultLabel },
    ...(!inList && !custom ? [{ value: value.model, label: `${value.model} (custom)` }] : []),
    ...info.models.map((m) => ({ value: m, label: m })),
    { value: OTHER, label: "Other…" },
  ];
  const effortOpts: SelectOption[] = [
    { value: "", label: info.default_effort ? `${defaultLabel} (${info.default_effort})` : defaultLabel },
    ...(value.effort && !efforts.includes(value.effort) ? [{ value: value.effort, label: `${value.effort} (unavailable)` }] : []),
    ...efforts.map((x) => ({ value: x, label: x })),
  ];

  return (
    <>
      {showBackend && (
        <Field label="Backend">
          {({ id }) => <Select id={id} block disabled={disabled} value={backend} onChange={pickBackend} options={backendOpts} />}
        </Field>
      )}
      <Field label="Model">
        {({ id }) => (
          <>
            <Select id={id} block disabled={disabled} value={custom ? OTHER : value.model} onChange={pickModel} options={modelOpts} />
            {custom && (
              <Input disabled={disabled} value={value.model} placeholder="Model id" aria-label="Custom model id" autoFocus mono
                onChange={(e) => onChange({ model: e.target.value.trim() })} />
            )}
          </>
        )}
      </Field>
      <Field label="Effort" hint={effortOff ? `${info.name} has no effort setting (its args do not use {effort})` : undefined}>
        {({ id, describedBy }) => (
          <Select id={id} aria-describedby={describedBy} block disabled={disabled || effortOff} value={value.effort} onChange={(effort) => onChange({ effort })}
            options={effortOpts} />
        )}
      </Field>
    </>
  );
}
