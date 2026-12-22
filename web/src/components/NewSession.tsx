import { useState, type FormEvent } from "react";
import { api } from "../api";
import { Button, Dialog, Field, Input } from "../ui";

// NewSession starts a Claude session in a directory. Name and command are
// optional; without a command bc runs Claude with its hooks.
export function NewSession({ suggestions, initial, onClose, onCreated }: {
  suggestions: string[]; initial: string; onClose: () => void; onCreated: (dir: string, id: string) => void;
}) {
  const [dir, setDir] = useState(initial);
  const [cmd, setCmd] = useState("");
  const [name, setName] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const listId = "bc-dirs";
  const dirOk = dir.trim() !== "";

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!dirOk || busy) return;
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
    <Dialog
      open
      onOpenChange={(o) => { if (!o) onClose(); }}
      title="Start a session"
      description="Claude runs in the directory you choose, with bc's hooks attached."
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>Cancel</Button>
          <Button variant="primary" type="submit" form="new-session" disabled={!dirOk} busy={busy}>
            {busy ? "Starting…" : "Start session"}
          </Button>
        </>
      }
    >
      <form id="new-session" className="form-stack" onSubmit={submit}>
        <Field label="Directory" hint={suggestions.length ? "Pick a known project or type a path." : undefined}>
          {({ id, describedBy, invalid }) => (
            <Input id={id} aria-describedby={describedBy} value={dir} onChange={(e) => setDir(e.target.value)} list={listId}
              placeholder="/path/to/repo" required mono autoFocus invalid={invalid || (!dirOk && err !== null)} spellCheck={false} />
          )}
        </Field>
        <datalist id={listId}>{suggestions.map((s) => <option key={s} value={s} />)}</datalist>
        <Field label="Name" hint="Optional. You can use it instead of the id, for example backend-refactor.">
          {({ id, describedBy }) => <Input id={id} aria-describedby={describedBy} value={name} onChange={(e) => setName(e.target.value)} placeholder="backend-refactor" />}
        </Field>
        <Field label="Command" hint="Leave empty to run Claude with bc's hooks.">
          {({ id, describedBy }) => <Input id={id} aria-describedby={describedBy} value={cmd} onChange={(e) => setCmd(e.target.value)} placeholder="claude --model sonnet" mono spellCheck={false} />}
        </Field>
        {err && <p className="error" role="alert">{err}</p>}
      </form>
    </Dialog>
  );
}
