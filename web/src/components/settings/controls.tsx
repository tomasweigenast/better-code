import { useEffect, useState, type ReactNode } from "react";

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

export function StatusLine({ status }: { status: Status }) {
  if (!status) return null;
  return <p className={status.ok ? "save-ok" : "error"} role="status">{status.text}</p>;
}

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

// Section is one titled group of options with an explanation.
export function Section({ title, help, children }: { title: string; help: ReactNode; children?: ReactNode }) {
  return (
    <section className="set-section">
      <header>
        <h3>{title}</h3>
        <p className="muted">{help}</p>
      </header>
      {children}
    </section>
  );
}

// Choice is a radio list where every option explains itself.
export function Choice<T extends string>({ name, value, options, onChange }: {
  name: string; value: T; onChange: (v: T) => void;
  options: { value: T; label: ReactNode; help?: ReactNode }[];
}) {
  return (
    <div className="choices" role="radiogroup">
      {options.map((o) => (
        <label key={o.value} className={`choice ${value === o.value ? "on" : ""}`}>
          <input type="radio" name={name} checked={value === o.value} onChange={() => onChange(o.value)} />
          <span>
            <strong>{o.label}</strong>
            {o.help && <span className="muted small">{o.help}</span>}
          </span>
        </label>
      ))}
    </div>
  );
}

function moved<T>(list: T[], i: number, d: number): T[] {
  const j = i + d;
  if (j < 0 || j >= list.length) return list;
  const out = [...list];
  [out[i], out[j]] = [out[j], out[i]];
  return out;
}

// OrderedChecklist picks a subset of options in a chosen order: checked
// options come first, in order, and can be moved up and down.
export function OrderedChecklist({ value, options, onChange }: {
  value: string[]; onChange: (v: string[]) => void;
  options: { value: string; label: ReactNode; help?: ReactNode }[];
}) {
  const rest = options.filter((o) => !value.includes(o.value)).map((o) => o.value);
  const order = [...value.filter((v) => options.some((o) => o.value === v)), ...rest];
  return (
    <ol className="checklist">
      {order.map((v) => {
        const o = options.find((x) => x.value === v)!;
        const on = value.includes(v);
        const i = value.indexOf(v);
        return (
          <li key={v} className={on ? "on" : ""}>
            <label className="choice">
              <input type="checkbox" checked={on}
                onChange={() => onChange(on ? value.filter((x) => x !== v) : [...value, v])} />
              <span>
                <strong>{on && <span className="step-no">{i + 1}</span>}{o.label}</strong>
                {o.help && <span className="muted small">{o.help}</span>}
              </span>
            </label>
            {on && (
              <span className="pipe-move">
                <button type="button" className="mini icon" disabled={i === 0} onClick={() => onChange(moved(value, i, -1))} aria-label="Earlier">↑</button>
                <button type="button" className="mini icon" disabled={i === value.length - 1} onClick={() => onChange(moved(value, i, 1))} aria-label="Later">↓</button>
              </span>
            )}
          </li>
        );
      })}
    </ol>
  );
}

// ChipList edits a list of short strings: add with the input (Enter), reorder
// with the arrows, remove with ×. Extra buttons (inserts) add fixed values.
export function ChipList({ value, onChange, placeholder, inserts, label }: {
  value: string[]; onChange: (v: string[]) => void; placeholder: string; label: string;
  inserts?: { value: string; help: string }[];
}) {
  const [draft, setDraft] = useState("");
  const add = (v: string) => {
    if (v === "") return;
    onChange([...value, v]);
    setDraft("");
  };
  return (
    <div className="chips-edit">
      <ol className="chips" aria-label={label}>
        {value.map((v, i) => (
          <li key={i} className="chip">
            <button type="button" className="chip-move" disabled={i === 0} onClick={() => onChange(moved(value, i, -1))} aria-label={`Move ${v} left`}>‹</button>
            <code>{v === "" ? '""' : v}</code>
            <button type="button" className="chip-move" disabled={i === value.length - 1} onClick={() => onChange(moved(value, i, 1))} aria-label={`Move ${v} right`}>›</button>
            <button type="button" className="pipe-x" onClick={() => onChange(value.filter((_, j) => j !== i))} aria-label={`Remove ${v}`}>×</button>
          </li>
        ))}
        {value.length === 0 && <li className="muted small">None</li>}
      </ol>
      <div className="chip-add">
        <input value={draft} placeholder={placeholder} spellCheck={false} aria-label={`Add to ${label}`}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); add(draft.trim()); } }} />
        <button type="button" className="mini" disabled={!draft.trim()} onClick={() => add(draft.trim())}>Add</button>
        {inserts?.map((x) => (
          <button key={x.value} type="button" className="mini" title={x.help} onClick={() => add(x.value)}>+ {x.value}</button>
        ))}
      </div>
    </div>
  );
}

// KeyValueRows edits a string map as rows.
export function KeyValueRows({ value, onChange, keyLabel, valueLabel, keyPlaceholder, valuePlaceholder }: {
  value: Record<string, string>; onChange: (v: Record<string, string>) => void;
  keyLabel: string; valueLabel: string; keyPlaceholder?: string; valuePlaceholder?: string;
}) {
  // Rows are kept as a list so a key can be edited (or be empty) while typing.
  const [rows, setRows] = useState<[string, string][]>(() => Object.entries(value));
  const sig = JSON.stringify(value);
  useEffect(() => {
    const cur = Object.fromEntries(rows.filter(([k]) => k !== ""));
    if (JSON.stringify(cur) !== sig) setRows(Object.entries(value));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sig]);
  const push = (r: [string, string][]) => {
    setRows(r);
    onChange(Object.fromEntries(r.filter(([k]) => k.trim() !== "").map(([k, v]) => [k.trim(), v])));
  };
  return (
    <div className="kv">
      {rows.length > 0 && (
        <div className="kv-row kv-head muted small"><span>{keyLabel}</span><span>{valueLabel}</span><span /></div>
      )}
      {rows.map(([k, v], i) => (
        <div key={i} className="kv-row">
          <input value={k} placeholder={keyPlaceholder} spellCheck={false} aria-label={keyLabel}
            onChange={(e) => push(rows.map((r, j) => (j === i ? [e.target.value, r[1]] : r)))} />
          <input value={v} placeholder={valuePlaceholder} spellCheck={false} aria-label={valueLabel}
            onChange={(e) => push(rows.map((r, j) => (j === i ? [r[0], e.target.value] : r)))} />
          <button type="button" className="mini danger" onClick={() => push(rows.filter((_, j) => j !== i))} aria-label="Remove row">×</button>
        </div>
      ))}
      <button type="button" className="mini" onClick={() => setRows([...rows, ["", ""]])}>+ Add</button>
    </div>
  );
}
