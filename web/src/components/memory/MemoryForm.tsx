import { useState } from "react";
import { memory } from "../../api";
import { TYPE_LABEL, TYPES } from "../../memory/model";
import type { Memory, MemoryType } from "../../types";
import { Button, Dialog, Field, Input, Select, Textarea, errText } from "../../ui";

export interface Draft {
  type: MemoryType;
  title: string;
  content: string;
  topic: string;
}

export const MAX_TITLE = 200;
export const MAX_CONTENT = 8000;

export function draftOf(m?: Partial<Memory>): Draft {
  return { type: m?.type ?? "fact", title: m?.title ?? "", content: m?.content ?? "", topic: m?.topic_key ?? "" };
}

// validate returns the first problem with a draft, or "" when it can be saved.
export function validate(d: Draft): string {
  if (!d.title.trim()) return "Give the memory a title.";
  if (d.title.length > MAX_TITLE) return `The title is longer than ${MAX_TITLE} characters.`;
  if (!d.content.trim()) return "The content is empty.";
  if (d.content.length > MAX_CONTENT) return `The content is longer than ${MAX_CONTENT} characters. Make it shorter or split it.`;
  return "";
}

// MemoryFields is the shared form of a memory: type, title, content and an
// optional topic key (a stable key updates the memory instead of duplicating it).
export function MemoryFields({ draft, onChange, disabled }: { draft: Draft; onChange: (d: Draft) => void; disabled?: boolean }) {
  const set = (p: Partial<Draft>) => onChange({ ...draft, ...p });
  return (
    <div className="mem-fields">
      <div className="mem-edit-row">
        <Field label="Type">
          {(f) => (
            <Select block value={draft.type} onChange={(v) => set({ type: v as MemoryType })} disabled={disabled} aria-describedby={f.describedBy}
              aria-label="Type" options={TYPES.map((t) => ({ value: t, label: TYPE_LABEL[t] }))} />
          )}
        </Field>
        <Field label="Topic key (optional)" hint="A stable key updates this memory instead of adding another.">
          {(f) => <Input id={f.id} mono value={draft.topic} disabled={disabled} maxLength={120} aria-describedby={f.describedBy}
            onChange={(e) => set({ topic: e.target.value })} placeholder="e.g. db-migrations" />}
        </Field>
      </div>
      <Field label="Title" hint={`${draft.title.length}/${MAX_TITLE}`}>
        {(f) => <Input id={f.id} value={draft.title} disabled={disabled} maxLength={MAX_TITLE} aria-describedby={f.describedBy}
          onChange={(e) => set({ title: e.target.value })} placeholder="One line that says what it is" />}
      </Field>
      <Field label="Content" hint={`${draft.content.length}/${MAX_CONTENT}. Plain text; markdown shows as formatted text.`}>
        {(f) => <Textarea id={f.id} rows={7} value={draft.content} disabled={disabled} maxLength={MAX_CONTENT} aria-describedby={f.describedBy}
          onChange={(e) => set({ content: e.target.value })} />}
      </Field>
    </div>
  );
}

// AddMemoryDialog saves a memory written by the person (provenance: dashboard).
export function AddMemoryDialog({ root, open, onOpenChange, onSaved }: {
  root: string;
  open: boolean;
  onOpenChange: (o: boolean) => void;
  onSaved: (m: Memory) => void;
}) {
  const [draft, setDraft] = useState<Draft>(draftOf());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const problem = validate(draft);
  const close = (o: boolean) => {
    if (!o) {
      setError(null);
    }
    onOpenChange(o);
  };
  const save = async () => {
    if (problem) return;
    setBusy(true);
    setError(null);
    try {
      const m = await memory.add(root, { type: draft.type, title: draft.title.trim(), content: draft.content.trim(), topic_key: draft.topic.trim() || undefined });
      setDraft(draftOf());
      onSaved(m);
      onOpenChange(false);
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open={open} onOpenChange={close} title="Add memory" size="md"
      description="Saved right away and visible to the agents of this project from their next run."
      footer={
        <>
          <Button variant="ghost" onClick={() => close(false)}>Cancel</Button>
          <Button variant="primary" busy={busy} disabled={busy || problem !== ""} onClick={save}>Save memory</Button>
        </>
      }>
      <form onSubmit={(e) => { e.preventDefault(); save(); }}>
        <MemoryFields draft={draft} onChange={setDraft} disabled={busy} />
        {(error || problem && (draft.title || draft.content)) && (
          <p className="mem-error" role="alert">{error ?? problem}</p>
        )}
      </form>
    </Dialog>
  );
}

const SCAN_MODELS = [
  { value: "haiku", label: "haiku: fastest and cheapest" },
  { value: "sonnet", label: "sonnet: recommended" },
  { value: "opus", label: "opus: deepest and most expensive" },
];

// ScanDialog starts an agent that reads the codebase and proposes memories.
export function ScanDialog({ root, open, onOpenChange }: { root: string; open: boolean; onOpenChange: (o: boolean) => void }) {
  const [focus, setFocus] = useState("");
  const [model, setModel] = useState("sonnet");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const close = (o: boolean) => {
    if (!o) setError(null);
    onOpenChange(o);
  };
  const start = async () => {
    setBusy(true);
    setError(null);
    try {
      await memory.scan(root, { focus: focus.trim() || undefined, model });
      setFocus("");
      onOpenChange(false);
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open={open} onOpenChange={close} title="Suggest memories from the code" size="md"
      description="An agent reads this repository, its docs and its history, and proposes what later agents should know. It changes no files, and nothing is saved until you approve it."
      footer={
        <>
          <Button variant="ghost" onClick={() => close(false)}>Cancel</Button>
          <Button variant="primary" busy={busy} disabled={busy} onClick={start}>Analyze codebase</Button>
        </>
      }>
      <form className="mem-fields" onSubmit={(e) => { e.preventDefault(); start(); }}>
        <Field label="Focus (optional)" hint="Leave it empty to cover the whole repository.">
          {(f) => <Input id={f.id} value={focus} disabled={busy} maxLength={500} aria-describedby={f.describedBy}
            onChange={(e) => setFocus(e.target.value)} placeholder="e.g. authentication and permissions" />}
        </Field>
        <Field label="Model" hint="It uses your Claude account. A large repository can take several minutes.">
          {(f) => <Select id={f.id} block value={model} onChange={setModel} disabled={busy} aria-describedby={f.describedBy} options={SCAN_MODELS} />}
        </Field>
        {error && <p className="mem-error" role="alert">{error}</p>}
      </form>
    </Dialog>
  );
}
